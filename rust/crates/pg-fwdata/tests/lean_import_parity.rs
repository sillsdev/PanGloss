//! `import_file_lean` must equal `import_file` except for the import-stage inventory and decisions it omits.

use std::io::Write;
use std::path::{Path, PathBuf};

fn fixture_path() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/data/fixture.fwdata")
}

fn write_backup(dir: &Path) -> PathBuf {
    let fwdata = std::fs::read(fixture_path()).unwrap();
    let out = dir.join("Proj 1.fwbackup");
    let file = std::fs::File::create(&out).unwrap();
    let mut z = zip::ZipWriter::new(file);
    z.start_file("Proj 1.fwdata", zip::write::SimpleFileOptions::default())
        .unwrap();
    z.write_all(&fwdata).unwrap();
    z.finish().unwrap();
    out
}

fn assert_lean_matches_full(path: &Path) {
    let (mut full, full_report) = pg_fwdata::import_file(path).unwrap();
    let (lean, lean_report) = pg_fwdata::import_file_lean(path).unwrap();

    assert!(
        !full.conversion_provenance.import_load_decisions.is_empty(),
        "the full import must have decisions to omit"
    );
    assert!(lean.conversion_provenance.import_load_decisions.is_empty());
    assert_eq!(
        lean.conversion_provenance.graph_to_snapshot,
        Default::default()
    );
    full.conversion_provenance.import_load_decisions = Vec::new();
    full.conversion_provenance.graph_to_snapshot = Default::default();
    assert_eq!(lean, full, "{}", path.display());
    assert_eq!(lean_report, full_report, "{}", path.display());
}

#[test]
fn lean_import_matches_full_import_for_fwdata() {
    assert_lean_matches_full(&fixture_path());
}

#[test]
fn lean_import_matches_full_import_for_fwbackup() {
    let dir = tempfile::tempdir().unwrap();
    assert_lean_matches_full(&write_backup(dir.path()));
}

fn collect_projects(dir: &Path, paths: &mut Vec<PathBuf>) {
    for entry in std::fs::read_dir(dir).unwrap() {
        let path = entry.unwrap().path();
        if path.is_dir() {
            collect_projects(&path, paths);
        } else if path.extension().is_some_and(|ext| ext == "fwdata") {
            paths.push(path);
        }
    }
}

#[test]
fn lean_import_matches_previous_snapshot_on_staged_projects() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../conformance-staging");
    let mut paths = Vec::new();
    collect_projects(&root, &mut paths);
    assert!(!paths.is_empty());
    for path in paths {
        match (
            pg_fwdata::import_file(&path),
            pg_fwdata::import_file_lean(&path),
        ) {
            (Ok((mut full, full_report)), Ok((lean, lean_report))) => {
                full.conversion_provenance.import_load_decisions.clear();
                full.conversion_provenance.graph_to_snapshot = Default::default();
                assert_eq!(lean, full, "{}", path.display());
                assert_eq!(lean_report, full_report, "{}", path.display());
            }
            (Err(full), Err(lean)) => {
                assert_eq!(full.to_string(), lean.to_string(), "{}", path.display())
            }
            other => panic!("{}: import results differ: {other:?}", path.display()),
        }
    }
}

fn fixture_with_wfi_records(dir: &Path) -> PathBuf {
    let mut xml = std::fs::read_to_string(fixture_path()).unwrap();
    let extra = r#"
<rt class="CmAgent" guid="00000000-0000-0000-0000-000000000901">
<Human val="True" />
<Approves><objsur guid="00000000-0000-0000-0000-000000000911" t="r" /></Approves>
</rt>
<rt class="WfiWordform" guid="00000000-0000-0000-0000-000000000902">
<Checksum val="0" />
<Form><AUni ws="fx">kala</AUni></Form>
<SpellingStatus val="2" />
<Analyses><objsur guid="00000000-0000-0000-0000-000000000903" t="o" /></Analyses>
</rt>
<rt class="WfiAnalysis" guid="00000000-0000-0000-0000-000000000903" ownerguid="00000000-0000-0000-0000-000000000902">
<MorphBundles><objsur guid="00000000-0000-0000-0000-000000000904" t="o" /></MorphBundles>
<Evaluations><objsur guid="00000000-0000-0000-0000-000000000911" t="r" /></Evaluations>
<Meanings><objsur guid="00000000-0000-0000-0000-000000000905" t="o" /></Meanings>
</rt>
<rt class="WfiMorphBundle" guid="00000000-0000-0000-0000-000000000904" ownerguid="00000000-0000-0000-0000-000000000903">
<Form><AUni ws="fx">kala</AUni></Form>
</rt>
<rt class="WfiGloss" guid="00000000-0000-0000-0000-000000000905" ownerguid="00000000-0000-0000-0000-000000000903">
<Form><AUni ws="en">fish</AUni></Form>
</rt>
"#;
    let marker = "</languageproject>";
    xml = xml.replacen(marker, &format!("{extra}{marker}"), 1);
    let out = dir.join("wfi.fwdata");
    std::fs::write(&out, xml).unwrap();
    out
}

fn assert_wfi_option_parity(path: &Path) {
    let (base_snap, base_report) = pg_fwdata::import_file_lean(path).unwrap();
    assert!(!base_report.stored_analyses.is_empty());
    assert!(!base_report.wfi_glosses.is_empty());
    assert!(!base_report.wordform_spellings.is_empty());

    for (include_stored_analyses, include_wfi_glosses) in
        [(false, false), (true, false), (false, true), (true, true)]
    {
        let opts = pg_fwdata::ImportOptions {
            lean: true,
            include_stored_analyses,
            include_wfi_glosses,
        };
        let (mut snap, report) = pg_fwdata::import_file_with_options(path, opts).unwrap();
        assert_eq!(snap.grammar_hash(), base_snap.grammar_hash());
        for obj in &mut snap.conversion_provenance.source_objects {
            assert!(obj.handled, "{}", obj.class_name);
            let expected_retained = match obj.class_name.as_str() {
                "WfiMorphBundle" => include_stored_analyses,
                "CmAgent" | "WfiGloss" => include_wfi_glosses,
                "WfiAnalysis" => include_stored_analyses || include_wfi_glosses,
                _ => true,
            };
            assert_eq!(obj.retained, expected_retained, "{}", obj.class_name);
            obj.retained = true;
        }
        assert_eq!(snap, base_snap);
        assert_eq!(report.warnings, base_report.warnings);
        assert_eq!(report.wordform_spellings, base_report.wordform_spellings);
        if include_stored_analyses {
            assert_eq!(report.stored_analyses, base_report.stored_analyses);
        } else {
            assert!(report.stored_analyses.is_empty());
        }
        if include_wfi_glosses {
            assert_eq!(report.wfi_glosses, base_report.wfi_glosses);
        } else {
            assert!(report.wfi_glosses.is_empty());
        }
    }
}

#[derive(Default)]
struct RecordingObserver {
    events: Vec<String>,
}

impl pg_fwdata::FwdataRtObserver for RecordingObserver {
    fn begin_rt(&mut self, class: &str, guid: Option<&str>, owner_guid: Option<&str>) -> bool {
        self.events.push(format!(
            "begin:{class}:{}:{}",
            guid.unwrap_or(""),
            owner_guid.unwrap_or("")
        ));
        true
    }
    fn start_elem(&mut self, tag: &str, attrs: &[(&str, &str)]) {
        self.events.push(format!("start:{tag}:{attrs:?}"));
    }
    fn empty_elem(&mut self, tag: &str, attrs: &[(&str, &str)]) {
        self.events.push(format!("empty:{tag}:{attrs:?}"));
    }
    fn text(&mut self, text: &str) {
        self.events.push(format!("text:{text}"));
    }
    fn end_elem(&mut self) {
        self.events.push("end_elem".to_string());
    }
    fn end_rt(&mut self) {
        self.events.push("end_rt".to_string());
    }
}

#[test]
fn observing_import_skips_wfi_retention_while_forwarding_all_events() {
    let dir = tempfile::tempdir().unwrap();
    let fwdata = fixture_with_wfi_records(dir.path());

    let mut full_obs = RecordingObserver::default();
    let (base_snap, base_report) =
        pg_fwdata::import_file_lean_observing(&fwdata, &mut full_obs).unwrap();

    let mut skip_obs = RecordingObserver::default();
    let (mut snap, report) = pg_fwdata::import_file_with_options_observing(
        &fwdata,
        pg_fwdata::ImportOptions {
            lean: true,
            include_stored_analyses: false,
            include_wfi_glosses: false,
        },
        &mut skip_obs,
    )
    .unwrap();

    assert_eq!(skip_obs.events, full_obs.events);
    assert!(skip_obs
        .events
        .iter()
        .any(|e| e.starts_with("begin:WfiAnalysis:")));
    assert!(skip_obs
        .events
        .iter()
        .any(|e| e.starts_with("begin:WfiMorphBundle:")));
    assert!(skip_obs
        .events
        .iter()
        .any(|e| e.starts_with("begin:WfiGloss:")));
    assert!(skip_obs
        .events
        .iter()
        .any(|e| e.starts_with("begin:CmAgent:")));

    assert!(report.stored_analyses.is_empty());
    assert!(report.wfi_glosses.is_empty());
    assert_eq!(report.wordform_spellings, base_report.wordform_spellings);
    assert_eq!(report.warnings, base_report.warnings);
    assert_eq!(snap.grammar_hash(), base_snap.grammar_hash());
    for obj in &mut snap.conversion_provenance.source_objects {
        obj.retained = true;
    }
    assert_eq!(snap, base_snap);
}

#[test]
fn import_options_skip_wfi_records_with_lean_parity() {
    let dir = tempfile::tempdir().unwrap();
    let fwdata = fixture_with_wfi_records(dir.path());
    assert_wfi_option_parity(&fwdata);

    let backup = dir.path().join("wfi.fwbackup");
    let file = std::fs::File::create(&backup).unwrap();
    let mut z = zip::ZipWriter::new(file);
    z.start_file("wfi.fwdata", zip::write::SimpleFileOptions::default())
        .unwrap();
    z.write_all(&std::fs::read(&fwdata).unwrap()).unwrap();
    z.finish().unwrap();
    assert_wfi_option_parity(&backup);
}
