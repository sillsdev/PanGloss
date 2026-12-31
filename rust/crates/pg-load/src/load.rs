//! Read, validate and compile one grammar source.

#[cfg(feature = "fieldworks")]
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::Arc;
use std::time::Duration;

use pg_grammar::compile::issues::SubstrateReport;
use pg_grammar::compile::{
    AllomorphGateOutcome, CompileOptions, CompiledAllomorphOrder, CompiledMapping, CompiledOutput,
    EnvironmentResolution,
};
use pg_grammar::model::Grammar;
use pg_grammar::unsupported_rules::unsupported_rule_warnings;
use pg_snapshot::{ConversionIssue, InventoryDelta, LoadDecision, Snapshot, Warning};

use crate::{ImportDetail, LoadOptions, LoadRefusal, Source, SourceKind};

/// A loaded grammar and everything the load learned about it.
pub struct Loaded {
    pub grammar: Arc<Grammar>,
    /// The warnings in ADR 0008 order: the importer's, then [`Snapshot::validate`]'s, then the compile's, deduplicated.
    pub diagnostics: Vec<Warning>,
    pub substrate: SubstrateReport,
    /// The snapshot the grammar was compiled from; `None` for HC XML, and for [`compile_snapshot`], whose caller already owns it.
    pub snapshot: Option<Snapshot>,
    /// Analyses retained in a FieldWorks project; empty for any other source.
    #[cfg(feature = "fieldworks")]
    pub stored_analyses: Vec<pg_fwdata::StoredAnalysis>,
    /// The wordforms a person marked correct or incorrect in a FieldWorks project; empty for any other source.
    #[cfg(feature = "fieldworks")]
    pub wordform_spellings: pg_fwdata::WordformSpellings,
    /// The compile's facts-only outputs, empty unless the load asked for [`CompileDetail::Full`](pg_grammar::compile::CompileDetail::Full); `None` for HC XML, which is not compiled from a snapshot.
    pub compile: Option<CompileRecord>,
    /// How long the read-and-import and the compile took. A host that reports timings does so from these.
    pub import_elapsed: Duration,
    pub compile_elapsed: Duration,
    /// Raw file bytes read for a [`Source::Path`] load when [`LoadOptions::capture_source_bytes`] is set; `None` otherwise.
    pub source_bytes: Option<Vec<u8>>,
}

/// An unvalidated snapshot read from a FieldWorks project or snapshot `.json`, with its importer warnings and FieldWorks extras.
pub struct ReadSnapshot {
    pub snapshot: Snapshot,
    pub warnings: Vec<Warning>,
    /// Analyses retained in a FieldWorks project; empty for any other source.
    #[cfg(feature = "fieldworks")]
    pub stored_analyses: Vec<pg_fwdata::StoredAnalysis>,
    /// The wordforms a person marked correct or incorrect in a FieldWorks project; empty for any other source.
    #[cfg(feature = "fieldworks")]
    pub wordform_spellings: pg_fwdata::WordformSpellings,
    /// Human-approved `WfiGloss` entries extracted from a FieldWorks project; empty for any other source.
    #[cfg(feature = "fieldworks")]
    pub wfi_glosses: BTreeMap<String, Vec<String>>,
}

/// The compile's results apart from the grammar, warnings and substrate report; what the facts export reads.
#[derive(Debug)]
pub struct CompileRecord {
    pub inventory: InventoryDelta,
    pub load_decisions: Vec<LoadDecision>,
    pub issues: Vec<ConversionIssue>,
    pub environment_resolutions: Vec<EnvironmentResolution>,
    pub compiled_outputs: Vec<CompiledOutput>,
    pub compiled_mappings: Vec<CompiledMapping>,
    pub compiled_allomorph_order: Vec<CompiledAllomorphOrder>,
    pub allomorph_gates: Vec<AllomorphGateOutcome>,
    pub allomorph_output_ids: Vec<Option<u32>>,
}

/// What a refused compile still published: the facts export records a refusal from it. `allomorph_output_ids` is empty, as the refusal never assigned them.
impl From<pg_grammar::compile::issues::ConversionError> for CompileRecord {
    fn from(error: pg_grammar::compile::issues::ConversionError) -> Self {
        Self {
            inventory: error.inventory,
            load_decisions: error.load_decisions,
            issues: error.issues,
            environment_resolutions: error.environment_resolutions,
            compiled_outputs: error.compiled_outputs,
            compiled_mappings: error.compiled_mappings,
            compiled_allomorph_order: error.compiled_allomorph_order,
            allomorph_gates: error.allomorph_gates,
            allomorph_output_ids: Vec::new(),
        }
    }
}

/// Load a grammar source: read it, import it when it is a FieldWorks project, then [`compile_snapshot`].
pub fn load(source: Source<'_>, options: &LoadOptions) -> Result<Loaded, LoadRefusal> {
    let started = web_time::Instant::now();
    match source {
        Source::HcXml(xml) => load_hc_xml(xml),
        Source::SnapshotJson(json) => {
            let snapshot = Snapshot::from_json(json).map_err(LoadRefusal::SnapshotJson)?;
            compile_owned(snapshot, Vec::new(), Extras::default(), options, started)
        }
        Source::Path(path) => load_path(path, options, started),
    }
}

/// Validate `snapshot` and compile it. The warnings are `import_warnings`, then [`Snapshot::validate`]'s, then the compile's; validating here, once, is what keeps that order and the dangling-reference check the same for every host.
pub fn compile_snapshot(
    snapshot: &Snapshot,
    import_warnings: Vec<Warning>,
    options: &LoadOptions,
) -> Result<Loaded, LoadRefusal> {
    let started = web_time::Instant::now();
    compile(snapshot, import_warnings, options, Duration::ZERO, started).map_err(|error| {
        LoadRefusal::Compile {
            error,
            snapshot: None,
        }
    })
}

/// What an import returns besides the snapshot.
#[derive(Default)]
struct Extras {
    #[cfg(feature = "fieldworks")]
    stored_analyses: Vec<pg_fwdata::StoredAnalysis>,
    #[cfg(feature = "fieldworks")]
    wordform_spellings: pg_fwdata::WordformSpellings,
    #[cfg(feature = "fieldworks")]
    wfi_glosses: BTreeMap<String, Vec<String>>,
}

/// `load` of `Source::HcXml` alone. A host that only ever reads HermitCrab XML calls this, so that it does not link the snapshot compiler.
pub fn load_hc_xml(xml: &str) -> Result<Loaded, LoadRefusal> {
    load_hc_xml_since(xml, web_time::Instant::now())
}

fn load_hc_xml_since(xml: &str, started: web_time::Instant) -> Result<Loaded, LoadRefusal> {
    let grammar = pg_grammar::load(xml).map_err(|error| LoadRefusal::Compile {
        error,
        snapshot: None,
    })?;
    let mut diagnostics = pg_grammar::char_def_skip_warnings(&grammar);
    diagnostics.extend(unsupported_rule_warnings(&grammar));
    diagnostics.extend(pg_grammar::widened_class_warnings(&grammar));
    Ok(Loaded {
        grammar: Arc::new(grammar),
        diagnostics,
        substrate: SubstrateReport::default(),
        snapshot: None,
        #[cfg(feature = "fieldworks")]
        stored_analyses: Vec::new(),
        #[cfg(feature = "fieldworks")]
        wordform_spellings: Default::default(),
        compile: None,
        import_elapsed: started.elapsed(),
        compile_elapsed: Duration::ZERO,
        source_bytes: None,
    })
}

/// Read a snapshot-bearing file, a FieldWorks project or a snapshot `.json`, without compiling it: the snapshot and the importer's warnings. For a host that edits the snapshot and then [`compile_snapshot`]s it; [`Snapshot::validate`] runs at that compile, so the dangling-reference warnings describe the edited snapshot. HermitCrab XML has no snapshot and is refused.
pub fn read_snapshot(
    path: &Path,
    import: ImportDetail,
) -> Result<(Snapshot, Vec<Warning>), LoadRefusal> {
    let read = read_snapshot_with_extras(path, import)?;
    Ok((read.snapshot, read.warnings))
}

/// As `read_snapshot`, also returning FieldWorks extras (`stored_analyses`, `wordform_spellings`, `wfi_glosses`).
pub fn read_snapshot_with_extras(
    path: &Path,
    import: ImportDetail,
) -> Result<ReadSnapshot, LoadRefusal> {
    let options = LoadOptions {
        import,
        include_stored_analyses: true,
        include_wfi_glosses: true,
        ..Default::default()
    };
    read_snapshot_with_options(path, &options)
}

/// As `read_snapshot_with_extras`, gating stored analyses and `WfiGloss` retention on `options`.
pub fn read_snapshot_with_options(
    path: &Path,
    options: &LoadOptions,
) -> Result<ReadSnapshot, LoadRefusal> {
    let (snapshot, warnings, extras) = read_path(path, options)?;
    #[cfg(not(feature = "fieldworks"))]
    let _ = extras;
    Ok(ReadSnapshot {
        snapshot,
        warnings,
        #[cfg(feature = "fieldworks")]
        stored_analyses: extras.stored_analyses,
        #[cfg(feature = "fieldworks")]
        wordform_spellings: extras.wordform_spellings,
        #[cfg(feature = "fieldworks")]
        wfi_glosses: extras.wfi_glosses,
    })
}

fn load_path(
    path: &Path,
    options: &LoadOptions,
    started: web_time::Instant,
) -> Result<Loaded, LoadRefusal> {
    let shown = path.display();
    let kind = SourceKind::sniff(path);
    if !options.capture_source_bytes {
        if kind == SourceKind::HcXml {
            let xml = fs::read_to_string(path)
                .map_err(|error| LoadRefusal::Input(format!("read {shown}: {error}")))?;
            return load_hc_xml_since(&xml, started);
        }
        let (snapshot, import_warnings, extras) = read_path(path, options)?;
        return compile_owned(snapshot, import_warnings, extras, options, started);
    }
    if !cfg!(feature = "fieldworks") && kind.is_fieldworks() {
        read_fieldworks(path, options)?;
    }
    let bytes =
        fs::read(path).map_err(|error| LoadRefusal::Input(format!("read {shown}: {error}")))?;
    let mut loaded = match kind {
        SourceKind::HcXml => {
            let xml = std::str::from_utf8(&bytes)
                .map_err(|error| LoadRefusal::Input(format!("read {shown}: {error}")))?;
            load_hc_xml_since(xml, started)?
        }
        SourceKind::SnapshotJson => {
            let json = std::str::from_utf8(&bytes)
                .map_err(|error| LoadRefusal::Input(format!("read {shown}: {error}")))?;
            let snapshot = Snapshot::from_json(json)
                .map_err(|error| LoadRefusal::Input(format!("parse snapshot {shown}: {error}")))?;
            compile_owned(snapshot, Vec::new(), Extras::default(), options, started)?
        }
        SourceKind::FwData | SourceKind::FwBackup => {
            let (snapshot, import_warnings, extras) = read_fieldworks(path, options)?;
            verify_source_unchanged(path, &bytes)?;
            compile_owned(snapshot, import_warnings, extras, options, started)?
        }
    };
    loaded.source_bytes = Some(bytes);
    Ok(loaded)
}

fn verify_source_unchanged(path: &Path, before: &[u8]) -> Result<(), LoadRefusal> {
    let shown = path.display();
    let after = fs::read(path)
        .map_err(|error| LoadRefusal::Input(format!("read {shown} after import: {error}")))?;
    if after != before {
        return Err(LoadRefusal::Input(format!(
            "source changed while importing {shown}; refusing to identify a different input"
        )));
    }
    Ok(())
}

fn read_path(
    path: &Path,
    options: &LoadOptions,
) -> Result<(Snapshot, Vec<Warning>, Extras), LoadRefusal> {
    let shown = path.display();
    match SourceKind::sniff(path) {
        SourceKind::HcXml => Err(LoadRefusal::Input(format!(
            "read {shown}: HermitCrab XML has no snapshot"
        ))),
        SourceKind::SnapshotJson => {
            let json = fs::read_to_string(path)
                .map_err(|error| LoadRefusal::Input(format!("read {shown}: {error}")))?;
            // Release the JSON text before the typed snapshot is compiled.
            let snapshot = Snapshot::from_json(&json)
                .map_err(|error| LoadRefusal::Input(format!("parse snapshot {shown}: {error}")))?;
            Ok((snapshot, Vec::new(), Extras::default()))
        }
        SourceKind::FwData | SourceKind::FwBackup => read_fieldworks(path, options),
    }
}

#[cfg(feature = "fieldworks")]
fn read_fieldworks(
    path: &Path,
    options: &LoadOptions,
) -> Result<(Snapshot, Vec<Warning>, Extras), LoadRefusal> {
    let full = matches!(options.import, ImportDetail::Full);
    // Full provenance retains every class `import_file` retains without opting the snapshot into `wfi_glosses`.
    let import_options = pg_fwdata::ImportOptions {
        lean: !full,
        include_stored_analyses: options.include_stored_analyses || full,
        include_wfi_glosses: options.include_wfi_glosses || full,
    };
    let (snapshot, report) = pg_fwdata::import_file_with_options(path, import_options)
        .map_err(|error| LoadRefusal::Input(format!("import {}: {error}", path.display())))?;
    let extras = Extras {
        stored_analyses: report.stored_analyses,
        wordform_spellings: report.wordform_spellings,
        wfi_glosses: report.wfi_glosses,
    };
    Ok((snapshot, report.warnings, extras))
}

#[cfg(not(feature = "fieldworks"))]
fn read_fieldworks(
    path: &Path,
    _options: &LoadOptions,
) -> Result<(Snapshot, Vec<Warning>, Extras), LoadRefusal> {
    Err(LoadRefusal::Input(format!(
        "import {}: this build of pg-load has no FieldWorks importer (cargo feature `fieldworks` is off)",
        path.display()
    )))
}

/// Compile a snapshot the load owns, handing it back inside the result or the refusal.
fn compile_owned(
    #[cfg_attr(not(feature = "fieldworks"), allow(unused_mut))] mut snapshot: Snapshot,
    import_warnings: Vec<Warning>,
    extras: Extras,
    options: &LoadOptions,
    started: web_time::Instant,
) -> Result<Loaded, LoadRefusal> {
    #[cfg(feature = "fieldworks")]
    if options.include_wfi_glosses
        && snapshot.wfi_glosses.is_empty()
        && !extras.wfi_glosses.is_empty()
    {
        snapshot.wfi_glosses = extras.wfi_glosses.clone();
    }
    let import_elapsed = started.elapsed();
    match compile(
        &snapshot,
        import_warnings,
        options,
        import_elapsed,
        web_time::Instant::now(),
    ) {
        Ok(mut loaded) => {
            loaded.snapshot = Some(snapshot);
            #[cfg(feature = "fieldworks")]
            {
                loaded.stored_analyses = extras.stored_analyses;
                loaded.wordform_spellings = extras.wordform_spellings;
            }
            #[cfg(not(feature = "fieldworks"))]
            let _ = extras;
            Ok(loaded)
        }
        Err(error) => Err(LoadRefusal::Compile {
            error,
            snapshot: Some(Box::new(snapshot)),
        }),
    }
}

fn compile(
    snapshot: &Snapshot,
    mut import_warnings: Vec<Warning>,
    options: &LoadOptions,
    import_elapsed: Duration,
    started: web_time::Instant,
) -> Result<Loaded, pg_grammar::GrammarError> {
    import_warnings.extend(snapshot.validate());
    let output = pg_grammar::compile_project(
        snapshot,
        &CompileOptions {
            detail: options.detail,
            semantic_loss: options.semantic_loss,
            import_warnings,
            include_wfi_glosses: options.include_wfi_glosses,
        },
    )?;
    let mut diagnostics = output.warnings;
    diagnostics.extend(unsupported_rule_warnings(&output.grammar));
    diagnostics.extend(pg_grammar::widened_class_warnings(&output.grammar));
    Ok(Loaded {
        grammar: Arc::new(output.grammar),
        diagnostics,
        substrate: output.substrate,
        snapshot: None,
        #[cfg(feature = "fieldworks")]
        stored_analyses: Vec::new(),
        #[cfg(feature = "fieldworks")]
        wordform_spellings: Default::default(),
        compile: Some(CompileRecord {
            inventory: output.inventory,
            load_decisions: output.load_decisions,
            issues: output.issues,
            environment_resolutions: output.environment_resolutions,
            compiled_outputs: output.compiled_outputs,
            compiled_mappings: output.compiled_mappings,
            compiled_allomorph_order: output.compiled_allomorph_order,
            allomorph_gates: output.allomorph_gates,
            allomorph_output_ids: output.allomorph_output_ids,
        }),
        import_elapsed,
        compile_elapsed: started.elapsed(),
        source_bytes: None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use pg_snapshot::{ImportWarningCode, NaturalClass};

    const SAMPLE_SNAPSHOT: &str =
        include_str!("../../../../docs/formats/examples/trace-details-v2-sample.snapshot.json");

    fn sample() -> Snapshot {
        Snapshot::from_json(SAMPLE_SNAPSHOT).expect("the sample snapshot parses")
    }

    fn with_dangling_class() -> Snapshot {
        let mut snapshot = sample();
        snapshot
            .phonology
            .natural_classes
            .push(NaturalClass::Segments {
                guid: "00000000-0000-0000-0000-0000000000aa".into(),
                name: "dangling".into(),
                display_name: None,
                phonemes: vec!["00000000-0000-0000-0000-0000000000bb".into()],
            });
        snapshot
    }

    fn marker(message: &str) -> Warning {
        Warning::new(ImportWarningCode::CompileFailed, message)
    }

    #[test]
    fn warnings_come_importer_then_validate_then_compile() {
        let snapshot = with_dangling_class();
        let validate = snapshot.validate();
        assert!(!validate.is_empty(), "the fixture must dangle");
        let loaded = compile_snapshot(
            &snapshot,
            vec![marker("from the importer")],
            &LoadOptions::default(),
        )
        .expect("compiles");
        assert_eq!(loaded.diagnostics[0].message, "from the importer");
        let after_import = &loaded.diagnostics[1..=validate.len()];
        assert_eq!(after_import, validate.as_slice());
    }

    #[test]
    fn a_snapshot_json_load_reports_the_dangling_references_a_fieldworks_load_does() {
        let json = with_dangling_class().to_json();
        let loaded = load(Source::SnapshotJson(&json), &LoadOptions::default()).expect("loads");
        let validate = with_dangling_class().validate();
        assert!(!validate.is_empty());
        assert_eq!(&loaded.diagnostics[..validate.len()], validate.as_slice());
        assert!(loaded.snapshot.is_some());
    }

    #[test]
    fn a_path_load_matches_the_text_load_for_json_in_any_extension_case() {
        let dir = std::env::temp_dir().join(format!("pg-load-case-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("grammar.JSON");
        std::fs::write(&path, SAMPLE_SNAPSHOT).unwrap();
        let by_path = load(Source::Path(&path), &LoadOptions::default()).expect("loads");
        let by_text = load(
            Source::SnapshotJson(SAMPLE_SNAPSHOT),
            &LoadOptions::default(),
        )
        .expect("loads");
        assert_eq!(by_path.diagnostics, by_text.diagnostics);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn grammar_only_leaves_the_facts_record_empty_and_full_fills_it() {
        let snapshot = sample();
        let lean = compile_snapshot(&snapshot, Vec::new(), &LoadOptions::default()).unwrap();
        assert!(lean.compile.as_ref().unwrap().compiled_outputs.is_empty());
        let full = compile_snapshot(
            &snapshot,
            Vec::new(),
            &LoadOptions {
                detail: pg_grammar::compile::CompileDetail::Full,
                ..Default::default()
            },
        )
        .unwrap();
        assert!(!full.compile.as_ref().unwrap().compiled_outputs.is_empty());
        assert_eq!(lean.diagnostics, full.diagnostics);
    }

    #[test]
    fn a_missing_file_is_an_input_refusal_naming_the_path() {
        let Err(LoadRefusal::Input(message)) = load(
            Source::Path(Path::new("/nonexistent/pg-load/grammar.xml")),
            &LoadOptions::default(),
        ) else {
            panic!("expected an input refusal");
        };
        assert!(
            message.starts_with("read /nonexistent/pg-load/grammar.xml: "),
            "{message}"
        );
    }

    #[test]
    fn a_malformed_snapshot_text_is_refused_not_compiled() {
        assert!(matches!(
            load(Source::SnapshotJson("{"), &LoadOptions::default()),
            Err(LoadRefusal::SnapshotJson(_))
        ));
    }

    const UNSUPPORTED: &str = "grammar.rule.unsupported-multi-segment-insertion";

    #[test]
    fn a_snapshot_grammar_with_a_two_sound_insertion_is_flagged() {
        use pg_snapshot::phonology::{
            PhonContext, PhonologicalRule, RewriteRhs, RewriteRule, RuleDirection,
        };
        let mut snapshot = sample();
        let sound = || PhonContext::Segment {
            phoneme: "ph-a".to_string(),
        };
        snapshot
            .phonology
            .rules
            .push(PhonologicalRule::Rewrite(RewriteRule {
                guid: "00000000-0000-0000-0000-0000000000cc".to_string(),
                name: "Double a".to_string(),
                direction: RuleDirection::LeftToRight,
                structural_description: Vec::new(),
                feature_constraint_variables: Vec::new(),
                right_hand_sides: vec![RewriteRhs {
                    structural_change: vec![sound(), sound()],
                    ..RewriteRhs::default()
                }],
            }));
        let loaded =
            compile_snapshot(&snapshot, Vec::new(), &LoadOptions::default()).expect("compiles");
        let found: Vec<_> = loaded
            .diagnostics
            .iter()
            .filter(|warning| warning.code == UNSUPPORTED)
            .collect();
        assert_eq!(found.len(), 1, "{:?}", loaded.diagnostics);
        assert_eq!(
            found[0].subjects[0].guid.as_deref(),
            Some("00000000-0000-0000-0000-0000000000cc")
        );
        assert_eq!(found[0].subjects[0].name.as_deref(), Some("Double a"));
    }

    #[test]
    fn read_snapshot_returns_the_snapshot_unvalidated_and_compile_snapshot_then_validates_it() {
        let dir = std::env::temp_dir().join(format!("pg-load-read-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("dangling.JSON");
        std::fs::write(&path, with_dangling_class().to_json()).unwrap();
        let (snapshot, import_warnings) = read_snapshot(&path, ImportDetail::Lean).expect("reads");
        assert!(import_warnings.is_empty());
        let validate = snapshot.validate();
        assert!(!validate.is_empty(), "the fixture must dangle");
        let loaded = compile_snapshot(&snapshot, import_warnings, &LoadOptions::default())
            .expect("compiles");
        assert_eq!(&loaded.diagnostics[..validate.len()], validate.as_slice());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn read_snapshot_refuses_hermitcrab_xml() {
        let Err(LoadRefusal::Input(message)) =
            read_snapshot(Path::new("grammar.xml"), ImportDetail::Lean)
        else {
            panic!("expected an input refusal");
        };
        assert!(message.contains("no snapshot"), "{message}");
    }

    #[test]
    fn capture_source_bytes_returns_exact_bytes_only_when_requested() {
        let dir = std::env::temp_dir().join(format!("pg-load-bytes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.json");
        std::fs::write(&path, SAMPLE_SNAPSHOT).unwrap();

        let without = load(Source::Path(&path), &LoadOptions::default()).expect("loads");
        assert!(without.source_bytes.is_none());

        let with = load(
            Source::Path(&path),
            &LoadOptions {
                capture_source_bytes: true,
                ..Default::default()
            },
        )
        .expect("loads");
        assert_eq!(
            with.source_bytes.as_deref(),
            Some(SAMPLE_SNAPSHOT.as_bytes())
        );
        assert_eq!(with.diagnostics, without.diagnostics);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn import_has_fatal_issues_matches_status_and_fatal_flag() {
        use pg_snapshot::{ConversionProvenance, IssueClass, SourceInventoryStatus};

        let mut provenance = ConversionProvenance::default();
        assert!(!crate::import_has_fatal_issues(&provenance));

        provenance.import_issues.push(ConversionIssue {
            code: ImportWarningCode::CompileFailed,
            class: IssueClass::AmbiguousSource,
            source: None,
            fatal: false,
            message: "warning".into(),
        });
        assert!(!crate::import_has_fatal_issues(&provenance));

        provenance.import_issues.push(ConversionIssue {
            code: ImportWarningCode::CompileFailed,
            class: IssueClass::AmbiguousSource,
            source: None,
            fatal: true,
            message: "fatal".into(),
        });
        assert!(crate::import_has_fatal_issues(&provenance));

        let status_only = ConversionProvenance {
            source_inventory_status: SourceInventoryStatus::ImportedWithFatalIssues,
            ..Default::default()
        };
        assert!(crate::import_has_fatal_issues(&status_only));
    }

    #[test]
    fn read_snapshot_with_extras_returns_unvalidated_snapshot_and_warnings() {
        let dir = std::env::temp_dir().join(format!("pg-load-extras-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("dangling.JSON");
        std::fs::write(&path, with_dangling_class().to_json()).unwrap();
        let read = read_snapshot_with_extras(&path, ImportDetail::Lean).expect("reads");
        assert!(read.warnings.is_empty());
        assert!(!read.snapshot.validate().is_empty());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn capture_source_bytes_returns_exact_bytes_for_hc_xml() {
        const SAMPLE_HC_XML: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>sample</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="pos1"><Name>n</Name></PartOfSpeech>
    </PartsOfSpeech>
    <PhonologicalFeatureSystem />
    <CharacterDefinitionTable id="tbl1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="seg1">
          <Representations><Representation>a</Representation></Representations>
        </SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <MorphologicalData>
      <Strata>
        <Stratum id="str1" characterDefinitionTable="tbl1">
          <Name>Surface</Name>
          <MorphologicalRules />
          <AffixTemplates />
          <LexicalEntries />
        </Stratum>
      </Strata>
    </MorphologicalData>
  </Language>
</HermitCrabInput>
"#;
        let dir = std::env::temp_dir().join(format!("pg-load-xml-bytes-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("sample.xml");
        std::fs::write(&path, SAMPLE_HC_XML).unwrap();

        let without = load(Source::Path(&path), &LoadOptions::default()).expect("loads");
        assert!(without.source_bytes.is_none());

        let with = load(
            Source::Path(&path),
            &LoadOptions {
                capture_source_bytes: true,
                ..Default::default()
            },
        )
        .expect("loads");
        assert_eq!(with.source_bytes.as_deref(), Some(SAMPLE_HC_XML.as_bytes()));
        assert_eq!(with.diagnostics, without.diagnostics);

        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn verify_source_unchanged_accepts_same_bytes_and_refuses_mismatch() {
        let dir = std::env::temp_dir().join(format!("pg-load-toctou-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("project.fwdata");
        std::fs::write(&path, b"before").unwrap();

        assert!(verify_source_unchanged(&path, b"before").is_ok());

        std::fs::write(&path, b"after").unwrap();
        let Err(LoadRefusal::Input(message)) = verify_source_unchanged(&path, b"before") else {
            panic!("expected an input refusal on changed source bytes");
        };
        assert!(
            message.starts_with("source changed while importing "),
            "{message}"
        );

        std::fs::remove_dir_all(&dir).unwrap();
    }
}
