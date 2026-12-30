//! `pangloss parse --translate`, from the invented FieldWorks project to the printed meaning.

use std::io::Write;
use std::path::Path;
use std::process::{Command, Output, Stdio};

fn parse(word: &str, flags: &[&str]) -> Output {
    let project = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");
    Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .arg("parse")
        .arg(project)
        .arg(word)
        .args(flags)
        .output()
        .expect("the command runs")
}

fn stdout(output: &Output) -> String {
    assert!(
        output.status.success(),
        "{}",
        String::from_utf8_lossy(&output.stderr)
    );
    String::from_utf8(output.stdout.clone()).expect("UTF-8")
}

#[test]
fn translate_prints_each_reading_after_the_parse_output() {
    let plain = stdout(&parse("klybeq", &[]));
    let translated = stdout(&parse("klybeq", &["--translate"]));
    assert_eq!(
        translated,
        format!("{plain}translation:\tplank\tentry\ntranslation:\tbench\tentry\n")
    );
    assert!(stdout(&parse("zevropabem", &["--translate"]))
        .ends_with("translation:\twe fought\tcomposed\n"));
}

#[test]
fn translate_says_when_a_limit_stopped_the_parse() {
    let output = parse("klybeq", &["--translate", "--work-cap", "1"]);
    let printed = String::from_utf8_lossy(&output.stdout);
    assert!(printed.contains("translation:\tpartial"), "{printed}");
}

#[test]
fn translate_does_not_go_with_a_trace() {
    let output = parse("klybeq", &["--translate", "--trace"]);
    assert!(!output.status.success());
    assert!(String::from_utf8_lossy(&output.stderr).contains("--translate"));
}

/// The compiled pack holds the word forms, so the phrase needs nothing but the pack.
#[test]
fn a_packed_project_says_the_irregular_past() {
    let project = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");
    let dir = tempfile::tempdir().expect("a scratch folder");
    let pack = dir.path().join("example.pgpack");
    let packed = Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .arg("pack")
        .arg(project)
        .arg("--out")
        .arg(&pack)
        .output()
        .expect("the command runs");
    stdout(&packed);
    let mut serve = Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .args(["serve", "--grammar"])
        .arg(&pack)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("serve starts");
    let request = concat!(
        r#"{"id":"1","op":"parse","word":"zedwezim","#,
        r#""analyses":true,"translation":true}"#,
        "\n"
    );
    let mut stdin = serve.stdin.take().expect("a pipe");
    stdin
        .write_all(request.as_bytes())
        .expect("the request is sent");
    drop(stdin);
    let printed = stdout(&serve.wait_with_output().expect("serve ends"));
    assert!(
        printed.contains(r#""text":"I sang","source":"composed""#),
        "{printed}"
    );
}

#[test]
fn translate_explain_and_ir_cli_modes() {
    let explained = stdout(&parse("zedwezimix", &["--translate=explain"]));
    assert!(explained.contains("error=unmapped-tag"), "{explained}");

    let ir = stdout(&parse("zedwezim", &["--translate=ir"]));
    assert!(ir.contains("\"irSchemaVersion\":1"), "{ir}");
    assert!(ir.contains("\"translationRevision\":"), "{ir}");
    assert!(ir.contains("\"irReadings\":"), "{ir}");
    assert!(ir.contains("\"readingId\":\"r0\""), "{ir}");
    assert!(ir.contains("\"meaningNode\":"), "{ir}");
    assert!(ir.contains("\"realizationTier\":"), "{ir}");
}

#[test]
fn translate_name_flag_marks_unparsed_word_as_name() {
    let out = stdout(&parse("Kelnor", &["--translate", "--name"]));
    assert!(
        out.ends_with("translation:\tKelnor\tname\n"),
        "unexpected output: {out}"
    );
    let bad = parse("Kelnor", &["--name"]);
    assert!(!bad.status.success());
    assert!(String::from_utf8_lossy(&bad.stderr).contains("--name"));
}

#[test]
fn include_wfi_glosses_requires_translate_and_overrides_when_opted_in() {
    let rejected = parse("klybeq", &["--include-wfi-glosses"]);
    assert!(!rejected.status.success());
    assert!(String::from_utf8_lossy(&rejected.stderr).contains("--include-wfi-glosses"));

    let base_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");
    let base_xml = std::fs::read_to_string(&base_path).expect("reads fixture");
    let extra = concat!(
        r#"<rt class="CmAgent" guid="20000000-0000-0000-0000-000000000099">"#,
        r#"<Human val="true" /><Name><AUni ws="en"></AUni></Name>"#,
        r#"<Approves><objsur guid="10000000-0000-0000-0000-000000000099" t="o" /></Approves>"#,
        r#"</rt>"#,
        r#"<rt class="WfiGloss" guid="30000000-0000-0000-0000-000000000091" ownerguid="40000000-0000-0000-0000-000000000099">"#,
        r#"<Form><AUni ws="en">human wood</AUni></Form></rt>"#,
        r#"<rt class="WfiGloss" guid="30000000-0000-0000-0000-000000000092" ownerguid="40000000-0000-0000-0000-000000000099">"#,
        r#"<Form><AUni ws="en">carved slab</AUni></Form></rt>"#,
        r#"<rt class="WfiAnalysis" guid="40000000-0000-0000-0000-000000000099" ownerguid="50000000-0000-0000-0000-000000000099">"#,
        r#"<Evaluations><objsur guid="10000000-0000-0000-0000-000000000099" t="r" /></Evaluations>"#,
        r#"<Meanings><objsur guid="30000000-0000-0000-0000-000000000091" t="o" />"#,
        r#"<objsur guid="30000000-0000-0000-0000-000000000092" t="o" /></Meanings></rt>"#,
        r#"<rt class="WfiWordform" guid="50000000-0000-0000-0000-000000000099">"#,
        r#"<Checksum val="0" /><Form><AUni ws="qaa-x-demo">klybeq</AUni></Form>"#,
        r#"<Analyses><objsur guid="40000000-0000-0000-0000-000000000099" t="o" /></Analyses></rt>"#,
    );
    let dir = tempfile::tempdir().expect("scratch dir");
    let fwdata = dir.path().join("with-wfi.fwdata");
    std::fs::write(
        &fwdata,
        base_xml.replace("</languageproject>", &format!("{extra}</languageproject>")),
    )
    .expect("writes fixture");

    let opt_out = stdout(
        &Command::new(env!("CARGO_BIN_EXE_pangloss"))
            .args(["parse"])
            .arg(&fwdata)
            .args(["klybeq", "--translate"])
            .output()
            .expect("runs"),
    );
    assert!(opt_out.contains("translation:\tplank\tentry"), "{opt_out}");
    assert!(!opt_out.contains("human wood"), "{opt_out}");

    let opt_in = stdout(
        &Command::new(env!("CARGO_BIN_EXE_pangloss"))
            .args(["parse"])
            .arg(&fwdata)
            .args(["klybeq", "--translate", "--include-wfi-glosses"])
            .output()
            .expect("runs"),
    );
    let lines: Vec<&str> = opt_in
        .lines()
        .filter(|l| l.starts_with("translation:"))
        .collect();
    assert_eq!(
        lines,
        [
            "translation:\thuman wood\tword-gloss",
            "translation:\tcarved slab\tword-gloss",
            "translation:\tplank\tentry",
            "translation:\tbench\tentry",
        ]
    );

    // Pack with --include-wfi-glosses carries the glosses into served parse answers.
    let pack = dir.path().join("with-wfi.pgpack");
    stdout(
        &Command::new(env!("CARGO_BIN_EXE_pangloss"))
            .arg("pack")
            .arg(&fwdata)
            .args(["--include-wfi-glosses", "--out"])
            .arg(&pack)
            .output()
            .expect("packs"),
    );
    let mut serve = Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .args(["serve", "--grammar"])
        .arg(&pack)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("serve starts");
    let req = concat!(
        r#"{"id":"1","op":"parse","word":"klybeq","analyses":true,"translation":true,"includeWfiGlosses":true}"#,
        "\n"
    );
    serve
        .stdin
        .take()
        .unwrap()
        .write_all(req.as_bytes())
        .unwrap();
    let served = stdout(&serve.wait_with_output().unwrap());
    assert!(
        served.contains(r#""text":"human wood","source":"word-gloss""#),
        "{served}"
    );
}

#[test]
fn wfi_glosses_match_nfd_and_work_with_without_and_live_serve() {
    let base_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");
    let base_xml = std::fs::read_to_string(&base_path).expect("reads fixture");
    let nfd_word = "klybe\u{0301}q";
    let nfc_word = "klyb\u{00e9}q";
    let extra = format!(
        concat!(
            r#"<rt class="CmAgent" guid="20000000-0000-0000-0000-000000000088">"#,
            r#"<Human val="true" /><Name><AUni ws="en"></AUni></Name>"#,
            r#"<Approves><objsur guid="10000000-0000-0000-0000-000000000088" t="o" /></Approves>"#,
            r#"</rt>"#,
            r#"<rt class="WfiGloss" guid="30000000-0000-0000-0000-000000000088" ownerguid="40000000-0000-0000-0000-000000000088">"#,
            r#"<Form><AUni ws="en">accented gloss</AUni></Form></rt>"#,
            r#"<rt class="WfiAnalysis" guid="40000000-0000-0000-0000-000000000088" ownerguid="50000000-0000-0000-0000-000000000088">"#,
            r#"<Evaluations><objsur guid="10000000-0000-0000-0000-000000000088" t="r" /></Evaluations>"#,
            r#"<Meanings><objsur guid="30000000-0000-0000-0000-000000000088" t="o" /></Meanings></rt>"#,
            r#"<rt class="WfiWordform" guid="50000000-0000-0000-0000-000000000088">"#,
            r#"<Checksum val="0" /><Form><AUni ws="qaa-x-demo">{nfd}</AUni></Form>"#,
            r#"<Analyses><objsur guid="40000000-0000-0000-0000-000000000088" t="o" /></Analyses></rt>"#,
            r#"<rt class="CmAgent" guid="20000000-0000-0000-0000-000000000089">"#,
            r#"<Human val="true" /><Name><AUni ws="en"></AUni></Name>"#,
            r#"<Approves><objsur guid="10000000-0000-0000-0000-000000000089" t="o" /></Approves>"#,
            r#"</rt>"#,
            r#"<rt class="WfiGloss" guid="30000000-0000-0000-0000-000000000089" ownerguid="40000000-0000-0000-0000-000000000089">"#,
            r#"<Form><AUni ws="en">plain gloss</AUni></Form></rt>"#,
            r#"<rt class="WfiAnalysis" guid="40000000-0000-0000-0000-000000000089" ownerguid="50000000-0000-0000-0000-000000000089">"#,
            r#"<Evaluations><objsur guid="10000000-0000-0000-0000-000000000089" t="r" /></Evaluations>"#,
            r#"<Meanings><objsur guid="30000000-0000-0000-0000-000000000089" t="o" /></Meanings></rt>"#,
            r#"<rt class="WfiWordform" guid="50000000-0000-0000-0000-000000000089">"#,
            r#"<Checksum val="0" /><Form><AUni ws="qaa-x-demo">klybeq</AUni></Form>"#,
            r#"<Analyses><objsur guid="40000000-0000-0000-0000-000000000089" t="o" /></Analyses></rt>"#,
        ),
        nfd = nfd_word,
    );
    let dir = tempfile::tempdir().expect("scratch dir");
    let fwdata = dir.path().join("nfd-wfi.fwdata");
    std::fs::write(
        &fwdata,
        base_xml.replace("</languageproject>", &format!("{extra}</languageproject>")),
    )
    .expect("writes fixture");

    for query in [nfc_word, nfd_word] {
        let out = stdout(
            &Command::new(env!("CARGO_BIN_EXE_pangloss"))
                .args(["parse"])
                .arg(&fwdata)
                .args([query, "--translate", "--include-wfi-glosses"])
                .output()
                .expect("runs"),
        );
        assert!(
            out.contains("translation:\taccented gloss\tword-gloss"),
            "query={query:?} out={out}"
        );
    }

    // Grab an unrelated entry GUID for `--without` so `klybeq` stays parsed.
    let without_id = base_xml
        .lines()
        .find(|line| line.contains("class=\"LexEntry\"") && line.contains("guid="))
        .and_then(|line| line.split("guid=\"").nth(1))
        .and_then(|rest| rest.split('"').next())
        .expect("fixture entry guid");
    let with_without = stdout(
        &Command::new(env!("CARGO_BIN_EXE_pangloss"))
            .args(["parse"])
            .arg(&fwdata)
            .args([
                "klybeq",
                "--without",
                without_id,
                "--translate",
                "--include-wfi-glosses",
            ])
            .output()
            .expect("runs"),
    );
    assert!(
        with_without.contains("translation:\tplain gloss\tword-gloss"),
        "{with_without}"
    );

    // Live `serve --grammar <fwdata> --include-wfi-glosses` serves WfiGlosses without packing.
    let mut serve = Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .args(["serve", "--include-wfi-glosses", "--grammar"])
        .arg(&fwdata)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .spawn()
        .expect("serve starts");
    let req = format!(
        r#"{{"id":"1","op":"parse","word":"{nfd_word}","analyses":true,"translation":true,"includeWfiGlosses":true}}"#
    );
    serve
        .stdin
        .take()
        .unwrap()
        .write_all(format!("{req}\n").as_bytes())
        .unwrap();
    let served = stdout(&serve.wait_with_output().unwrap());
    assert!(
        served.contains(r#""text":"accented gloss","source":"word-gloss""#),
        "{served}"
    );
}

fn run_batch_analyses(
    grammar: &Path,
    words: &[&str],
    extra_flags: &[&str],
) -> (Output, Vec<serde_json::Value>) {
    let dir = tempfile::tempdir().expect("scratch dir");
    let words_path = dir.path().join("words.txt");
    let out_path = dir.path().join("out.tsv");
    let analyses_path = dir.path().join("analyses.jsonl");
    std::fs::write(&words_path, format!("{}\n", words.join("\n"))).expect("writes words");
    let output = Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .arg("batch")
        .arg(grammar)
        .arg(&words_path)
        .arg("--out")
        .arg(&out_path)
        .arg("--analyses")
        .arg(&analyses_path)
        .args(extra_flags)
        .output()
        .expect("batch runs");
    let rows = std::fs::read_to_string(&analyses_path)
        .unwrap_or_default()
        .lines()
        .filter(|l| !l.trim().is_empty())
        .map(|l| serde_json::from_str::<serde_json::Value>(l).expect("valid JSONL row"))
        .collect();
    (output, rows)
}

#[test]
fn batch_translate_emits_basic_explain_ir_and_name_readings() {
    let project = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");

    // Without --translate, the translation member is omitted completely.
    let (plain_out, plain_rows) = run_batch_analyses(&project, &["klybeq"], &["--threads", "1"]);
    assert!(
        plain_out.status.success(),
        "{}",
        String::from_utf8_lossy(&plain_out.stderr)
    );
    assert_eq!(plain_rows.len(), 1);
    assert!(plain_rows[0].get("translation").is_none());

    // Basic mode on both serial and parallel paths.
    for threads in ["1", "2"] {
        let (out, rows) = run_batch_analyses(
            &project,
            &["klybeq", "zevropabem", "Kelnor"],
            &["--translate", "--threads", threads],
        );
        assert!(
            out.status.success(),
            "threads={threads}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_eq!(rows.len(), 3);
        let texts: Vec<&str> = rows[0]["translation"]["readings"]
            .as_array()
            .unwrap()
            .iter()
            .map(|r| r["text"].as_str().unwrap())
            .collect();
        assert_eq!(texts, ["plank", "bench"]);
        assert_eq!(
            rows[1]["translation"]["readings"][0]["text"].as_str(),
            Some("we fought")
        );
        assert_eq!(
            rows[1]["translation"]["readings"][0]["source"].as_str(),
            Some("composed")
        );
        assert!(rows[2]["translation"]["readings"]
            .as_array()
            .unwrap()
            .is_empty());
    }

    // --translate=explain includes per-piece provenance.
    let (exp_out, exp_rows) =
        run_batch_analyses(&project, &["zedwezimix"], &["--translate=explain"]);
    assert!(
        exp_out.status.success(),
        "{}",
        String::from_utf8_lossy(&exp_out.stderr)
    );
    let exp_json = exp_rows[0]["translation"].to_string();
    assert!(exp_json.contains("unmapped-tag"), "{exp_json}");

    // --translate=ir emits IR schema metadata and meaning nodes.
    let (ir_out, ir_rows) = run_batch_analyses(&project, &["zedwezim"], &["--translate=ir"]);
    assert!(
        ir_out.status.success(),
        "{}",
        String::from_utf8_lossy(&ir_out.stderr)
    );
    let ir = &ir_rows[0]["translation"];
    assert_eq!(ir["irSchemaVersion"].as_u64(), Some(1));
    assert!(ir.get("translationRevision").is_some());
    assert_eq!(ir["irReadings"][0]["readingId"].as_str(), Some("r0"));
    assert!(ir["irReadings"][0].get("meaningNode").is_some());
    assert!(ir["irReadings"][0].get("realizationTier").is_some());

    // --name fills unparsed words as proper names.
    let (name_out, name_rows) =
        run_batch_analyses(&project, &["Kelnor"], &["--translate", "--name"]);
    assert!(
        name_out.status.success(),
        "{}",
        String::from_utf8_lossy(&name_out.stderr)
    );
    assert_eq!(
        name_rows[0]["translation"]["readings"][0]["text"].as_str(),
        Some("Kelnor")
    );
    assert_eq!(
        name_rows[0]["translation"]["readings"][0]["source"].as_str(),
        Some("name")
    );

    // Words past --max-words omit translation rather than emitting a name fallback.
    let (lim_out, lim_rows) = run_batch_analyses(
        &project,
        &["klybeq", "Kelnor"],
        &["--translate", "--name", "--max-words", "1"],
    );
    assert!(
        lim_out.status.success(),
        "{}",
        String::from_utf8_lossy(&lim_out.stderr)
    );
    assert!(lim_rows[0].get("translation").is_some());
    assert_eq!(lim_rows[1]["notParsed"].as_bool(), Some(true));
    assert!(lim_rows[1].get("translation").is_none());
}

#[test]
fn batch_translate_flag_validation_and_wfi_glosses() {
    let base_path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");
    let dir = tempfile::tempdir().expect("scratch dir");
    let words_path = dir.path().join("words.txt");
    std::fs::write(&words_path, "klybeq\n").expect("writes words");

    // --translate requires --analyses.
    let no_analyses = Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .arg("batch")
        .arg(&base_path)
        .arg(&words_path)
        .arg("--translate")
        .output()
        .expect("runs");
    assert!(!no_analyses.status.success());
    assert!(String::from_utf8_lossy(&no_analyses.stderr).contains("--translate"));

    // --name and --include-wfi-glosses require --translate.
    let (no_tr_name, _) = run_batch_analyses(&base_path, &["klybeq"], &["--name"]);
    assert!(!no_tr_name.status.success());
    assert!(String::from_utf8_lossy(&no_tr_name.stderr).contains("--name"));

    let (no_tr_wfi, _) = run_batch_analyses(&base_path, &["klybeq"], &["--include-wfi-glosses"]);
    assert!(!no_tr_wfi.status.success());
    assert!(String::from_utf8_lossy(&no_tr_wfi.stderr).contains("--include-wfi-glosses"));

    // --include-wfi-glosses surfaces opted-in human-approved WfiGloss ahead of entry readings.
    let base_xml = std::fs::read_to_string(&base_path).expect("reads fixture");
    let extra = concat!(
        r#"<rt class="CmAgent" guid="20000000-0000-0000-0000-000000000077">"#,
        r#"<Human val="true" /><Name><AUni ws="en"></AUni></Name>"#,
        r#"<Approves><objsur guid="10000000-0000-0000-0000-000000000077" t="o" /></Approves>"#,
        r#"</rt>"#,
        r#"<rt class="WfiGloss" guid="30000000-0000-0000-0000-000000000077" ownerguid="40000000-0000-0000-0000-000000000077">"#,
        r#"<Form><AUni ws="en">batch human gloss</AUni></Form></rt>"#,
        r#"<rt class="WfiAnalysis" guid="40000000-0000-0000-0000-000000000077" ownerguid="50000000-0000-0000-0000-000000000077">"#,
        r#"<Evaluations><objsur guid="10000000-0000-0000-0000-000000000077" t="r" /></Evaluations>"#,
        r#"<Meanings><objsur guid="30000000-0000-0000-0000-000000000077" t="o" /></Meanings></rt>"#,
        r#"<rt class="WfiWordform" guid="50000000-0000-0000-0000-000000000077">"#,
        r#"<Checksum val="0" /><Form><AUni ws="qaa-x-demo">klybeq</AUni></Form>"#,
        r#"<Analyses><objsur guid="40000000-0000-0000-0000-000000000077" t="o" /></Analyses></rt>"#,
    );
    let fwdata = dir.path().join("batch-wfi.fwdata");
    std::fs::write(
        &fwdata,
        base_xml.replace("</languageproject>", &format!("{extra}</languageproject>")),
    )
    .expect("writes fixture");

    let (off_out, off_rows) = run_batch_analyses(&fwdata, &["klybeq"], &["--translate"]);
    assert!(
        off_out.status.success(),
        "{}",
        String::from_utf8_lossy(&off_out.stderr)
    );
    assert!(!off_rows[0]["translation"]
        .to_string()
        .contains("batch human gloss"));

    let (on_out, on_rows) = run_batch_analyses(
        &fwdata,
        &["klybeq"],
        &["--translate", "--include-wfi-glosses"],
    );
    assert!(
        on_out.status.success(),
        "{}",
        String::from_utf8_lossy(&on_out.stderr)
    );
    let first = &on_rows[0]["translation"]["readings"][0];
    assert_eq!(first["text"].as_str(), Some("batch human gloss"));
    assert_eq!(first["source"].as_str(), Some("word-gloss"));

    // --without retains opted-in WfiGlosses when --include-wfi-glosses is passed.
    let without_id = base_xml
        .lines()
        .find(|line| line.contains("class=\"LexEntry\"") && line.contains("guid="))
        .and_then(|line| line.split("guid=\"").nth(1))
        .and_then(|rest| rest.split('"').next())
        .expect("fixture entry guid");
    let (wo_out, wo_rows) = run_batch_analyses(
        &fwdata,
        &["klybeq"],
        &[
            "--without",
            without_id,
            "--translate",
            "--include-wfi-glosses",
        ],
    );
    assert!(
        wo_out.status.success(),
        "{}",
        String::from_utf8_lossy(&wo_out.stderr)
    );
    let wo_first = &wo_rows[0]["translation"]["readings"][0];
    assert_eq!(wo_first["text"].as_str(), Some("batch human gloss"));
    assert_eq!(wo_first["source"].as_str(), Some("word-gloss"));
}

#[test]
fn batch_translate_handles_partial_ir_name_valid_shape_screen_diagnostic_and_lexicon() {
    let project = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/word-translation.fwdata");
    let dir = tempfile::tempdir().expect("scratch dir");

    // 1. Valid-shape unparsed word ("gromek" uses only fixture segments) gets name fallback.
    let (vs_out, vs_rows) = run_batch_analyses(&project, &["gromek"], &["--translate", "--name"]);
    assert!(
        vs_out.status.success(),
        "{}",
        String::from_utf8_lossy(&vs_out.stderr)
    );
    assert_eq!(vs_rows[0]["invalidShape"].as_bool(), Some(false));
    assert_eq!(vs_rows[0]["translation"]["status"].as_str(), Some("ok"));
    assert_eq!(
        vs_rows[0]["translation"]["readings"][0]["text"].as_str(),
        Some("gromek")
    );
    assert_eq!(
        vs_rows[0]["translation"]["readings"][0]["source"].as_str(),
        Some("name")
    );

    // 2. --work-cap partial never gets masked by --name.
    let (cap_out, cap_rows) = run_batch_analyses(
        &project,
        &["klybeq"],
        &["--translate", "--name", "--work-cap", "1"],
    );
    assert!(
        cap_out.status.success(),
        "{}",
        String::from_utf8_lossy(&cap_out.stderr)
    );
    assert_eq!(
        cap_rows[0]["translation"]["status"].as_str(),
        Some("partial")
    );
    assert!(cap_rows[0]["translation"]["readings"]
        .as_array()
        .unwrap()
        .is_empty());

    // 3. --translate=ir --name emits a name fallback in irReadings as well.
    let (ir_out, ir_rows) =
        run_batch_analyses(&project, &["gromek"], &["--translate=ir", "--name"]);
    assert!(
        ir_out.status.success(),
        "{}",
        String::from_utf8_lossy(&ir_out.stderr)
    );
    let ir = &ir_rows[0]["translation"];
    assert_eq!(ir["irReadings"][0]["source"].as_str(), Some("name"));
    assert!(ir["irReadings"][0].get("meaningNode").is_some());

    // 4. --screen-first skip omits translation on screened rows even with --name.
    let (scr_out, scr_rows) = run_batch_analyses(
        &project,
        &["gromek"],
        &["--translate", "--name", "--screen-first", "skip"],
    );
    assert!(
        scr_out.status.success(),
        "{}",
        String::from_utf8_lossy(&scr_out.stderr)
    );
    assert_eq!(scr_rows[0]["screened"].as_bool(), Some(true));
    assert!(scr_rows[0].get("translation").is_none());

    // 5. Diagnostic run (--trace-rejections) refuses --translate.
    let words_path = dir.path().join("words.txt");
    let out_path = dir.path().join("out.tsv");
    let analyses_path = dir.path().join("analyses.jsonl");
    let diag_path = dir.path().join("diag.jsonl");
    std::fs::write(&words_path, "klybeq\n").expect("writes words");
    let diag_out = Command::new(env!("CARGO_BIN_EXE_pangloss"))
        .arg("batch")
        .arg(&project)
        .arg(&words_path)
        .arg("--out")
        .arg(&out_path)
        .arg("--analyses")
        .arg(&analyses_path)
        .arg("--trace-rejections")
        .arg(&diag_path)
        .arg("--translate")
        .output()
        .expect("runs");
    assert!(!diag_out.status.success());
    assert!(String::from_utf8_lossy(&diag_out.stderr).contains("--translate"));

    // 6. --lexicon forwards glossLanguage so English supplied-root glosses appear and non-English do not.
    let loaded = pg_load::load(
        pg_load::Source::Path(&project),
        &pg_load::LoadOptions::default(),
    )
    .expect("loads fixture");
    let semantic_hash = loaded
        .snapshot
        .as_ref()
        .expect("fwdata snapshot")
        .grammar_hash();
    let session = pg_service::Session::open(
        loaded.grammar,
        pg_service::GrammarSource {
            semantic_hash,
            writing_system_digest: None,
        },
        pg_parse::EngineConfig::cli(),
        pg_service::LoadReport::default(),
    );
    let lex = session.lexicon().expect("lexicon");
    let signatures = lex
        .catalog()
        .signatures()
        .iter()
        .map(|s| s.id.clone())
        .collect();
    lex.add(pg_lexicon::AddRequest {
        stem: "gromek".into(),
        gloss: String::new(),
        signatures,
        expected_revision: None,
    })
    .expect("adds stem");
    let mut en_doc = lex.export_document();
    en_doc.gloss_language = Some("en".into());
    en_doc.entries[0].gloss = "pebble".into();
    let en_path = dir.path().join("lex-en.json");
    std::fs::write(&en_path, serde_json::to_string(&en_doc).unwrap()).expect("writes en lexicon");

    let mut fr_doc = en_doc;
    fr_doc.gloss_language = Some("fr".into());
    let fr_path = dir.path().join("lex-fr.json");
    std::fs::write(&fr_path, serde_json::to_string(&fr_doc).unwrap()).expect("writes fr lexicon");

    let (en_out, en_rows) = run_batch_analyses(
        &project,
        &["gromekeq"],
        &["--translate", "--lexicon", en_path.to_str().unwrap()],
    );
    assert!(
        en_out.status.success(),
        "{}",
        String::from_utf8_lossy(&en_out.stderr)
    );
    assert!(
        en_rows[0]["translation"]["readings"]
            .to_string()
            .contains("pebble-A.SG"),
        "expected supplied English gloss in {}",
        en_rows[0]["translation"]
    );

    let (fr_out, fr_rows) = run_batch_analyses(
        &project,
        &["gromekeq"],
        &["--translate", "--lexicon", fr_path.to_str().unwrap()],
    );
    assert!(
        fr_out.status.success(),
        "{}",
        String::from_utf8_lossy(&fr_out.stderr)
    );
    assert!(
        fr_rows[0]["translation"]["readings"]
            .to_string()
            .contains("?-A.SG"),
        "expected unknown root gloss for non-English lexicon: {}",
        fr_rows[0]["translation"]
    );
    assert!(
        !fr_rows[0]["translation"]["readings"]
            .to_string()
            .contains("pebble"),
        "non-English supplied gloss must not appear: {}",
        fr_rows[0]["translation"]
    );
}
