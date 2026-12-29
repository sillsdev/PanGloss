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
