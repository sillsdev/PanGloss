//! `batch --screen-first`: words the plain screen rejects are not parsed, every word keeps the analyses of a run without the flag, and the flag is refused where skipping a parse would lose output (docs/formats/batch-tsv.md).

use std::io::{BufRead, BufReader, Read};
use std::path::Path;
use std::process::{Command, Output, Stdio};

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");

/// One root each over the letters a, t, k, K and é (written precomposed here): `kat` and `ké`.
const GRAMMAR: &str = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>ScreenFirstTest</Name>
    <PartsOfSpeech><PartOfSpeech id="n"><Name>Noun</Name></PartOfSpeech></PartsOfSpeech>
    <PhonologicalFeatureSystem>
      <SymbolicFeature id="seg6"><Name>SegId</Name>
        <Symbols><Symbol id="idA">a</Symbol><Symbol id="idT">t</Symbol><Symbol id="idK">k</Symbol><Symbol id="idE">e</Symbol><Symbol id="idC">c</Symbol></Symbols>
      </SymbolicFeature>
    </PhonologicalFeatureSystem>
    <CharacterDefinitionTable id="table1">
      <Name>Orthography</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="segA"><Representations><Representation>a</Representation></Representations>
          <FeatureValue feature="seg6" symbolValues="idA" /></SegmentDefinition>
        <SegmentDefinition id="segT"><Representations><Representation>t</Representation></Representations>
          <FeatureValue feature="seg6" symbolValues="idT" /></SegmentDefinition>
        <SegmentDefinition id="segK"><Representations><Representation>k</Representation></Representations>
          <FeatureValue feature="seg6" symbolValues="idK" /></SegmentDefinition>
        <SegmentDefinition id="segC"><Representations><Representation>K</Representation></Representations>
          <FeatureValue feature="seg6" symbolValues="idC" /></SegmentDefinition>
        <SegmentDefinition id="segE"><Representations><Representation>é</Representation></Representations>
          <FeatureValue feature="seg6" symbolValues="idE" /></SegmentDefinition>
      </SegmentDefinitions>
      <BoundaryDefinitions>
        <BoundaryDefinition id="bdry1"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>
      </BoundaryDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="table1">
        <Name>main</Name>
        <LexicalEntries>
          <LexicalEntry id="le1" partOfSpeech="n">
            <Allomorphs><Allomorph id="le1-1"><PhoneticShape>kat</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>kat</Gloss>
          </LexicalEntry>
          <LexicalEntry id="le2" partOfSpeech="n">
            <Allomorphs><Allomorph id="le2-1"><PhoneticShape>ké</PhoneticShape></Allomorph></Allomorphs>
            <Gloss>ke</Gloss>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
"#;

/// A second character table, which the cascade refuses by name.
fn refused_grammar() -> String {
    GRAMMAR.replace(
        "<NaturalClasses>",
        r#"<CharacterDefinitionTable id="table2"><Name>Other</Name><SegmentDefinitions></SegmentDefinitions></CharacterDefinitionTable><NaturalClasses>"#,
    )
}

/// A lexical-pattern root, the only way HermitCrab guesses.
fn pattern_grammar() -> String {
    GRAMMAR
        .replace(
            "<NaturalClasses></NaturalClasses>",
            r#"<NaturalClasses><SegmentNaturalClass id="ncV"><Name>V</Name><Segment segment="segA" /></SegmentNaturalClass></NaturalClasses>"#,
        )
        .replace(
            "</LexicalEntries>",
            r#"<LexicalEntry id="le3" partOfSpeech="n"><Allomorphs><Allomorph id="le3-1"><PhoneticShape>t[V]*k</PhoneticShape></Allomorph></Allomorphs><Gloss>pattern</Gloss></LexicalEntry></LexicalEntries>"#,
        )
}

/// `kat` parses, `tak`/`akt` are rejected, `kax` does not segment, `Kat` is a case the grammar does not spell, the two `ké` are NFC and NFD.
const WORDS: &str = "kat\ntak\nkax\nKat\nk\u{e9}\nke\u{301}\nakt\n";

fn run_in(dir: &Path, grammar: &str, words: &str, extra: &[&str]) -> Output {
    std::fs::write(dir.join("grammar.xml"), grammar).unwrap();
    std::fs::write(dir.join("words.txt"), words).unwrap();
    Command::new(BIN)
        .arg("batch")
        .arg(dir.join("grammar.xml"))
        .arg(dir.join("words.txt"))
        .arg("--out")
        .arg(dir.join("out.tsv"))
        .args(extra)
        .output()
        .expect("run pangloss batch")
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// The result rows with the elapsed column masked; `STARTED` lines are dropped.
fn rows(dir: &Path) -> Vec<Vec<String>> {
    std::fs::read_to_string(dir.join("out.tsv"))
        .unwrap()
        .lines()
        .filter(|l| !l.ends_with("\tSTARTED"))
        .map(|l| {
            let mut f: Vec<String> = l.split('\t').map(str::to_string).collect();
            f[2] = "_".into();
            f
        })
        .collect()
}

fn ok(dir: &Path, grammar: &str, words: &str, extra: &[&str]) -> (Vec<Vec<String>>, String) {
    let o = run_in(dir, grammar, words, extra);
    assert!(o.status.success(), "{}", stderr(&o));
    (rows(dir), stderr(&o))
}

fn jsonl(path: &Path) -> Vec<Value> {
    std::fs::read_to_string(path)
        .unwrap()
        .lines()
        .map(|l| {
            let mut v: Value = serde_json::from_str(l).unwrap();
            v.as_object_mut().unwrap().remove("elapsedMs");
            v
        })
        .collect()
}

#[test]
fn rejected_words_read_screened_and_every_analysis_is_unchanged() {
    for threads in ["1", "4"] {
        let dir = tempfile::tempdir().unwrap();
        let (plain, _) = ok(dir.path(), GRAMMAR, WORDS, &["--threads", threads]);
        let (first, err) = ok(
            dir.path(),
            GRAMMAR,
            WORDS,
            &["--threads", threads, "--screen-first", "skip"],
        );
        let statuses: Vec<&str> = first.iter().map(|r| r[3].as_str()).collect();
        assert_eq!(
            statuses,
            ["ok", "SCREENED", "SKIPPED", "SCREENED", "ok", "ok", "SCREENED"],
            "{err}"
        );
        for (a, b) in plain.iter().zip(&first) {
            assert_eq!(a.len(), b.len());
            assert_eq!(a[4], b[4], "signature of {}", a[1]);
            if b[3] != "SCREENED" {
                assert_eq!(a, b);
            }
        }
        assert!(plain.iter().all(|r| r[3] != "SCREENED"));
        assert!(
            err.contains("SCREENFIRST\tmode=skip\twords=7\tscreened=3"),
            "{err}"
        );
        assert!(!err.contains("warning:"), "{err}");
    }
}

#[test]
fn a_long_list_gives_the_same_rows_on_one_and_many_threads() {
    let words: String = (0..6000)
        .map(|i| ["kat\n", "tak\n", "k\u{e9}\n", "kkk\n"][i % 4])
        .collect();
    let dir = tempfile::tempdir().unwrap();
    let (one, _) = ok(
        dir.path(),
        GRAMMAR,
        &words,
        &[
            "--threads",
            "1",
            "--screen-first",
            "skip",
            "--max-words",
            "all",
        ],
    );
    let (many, _) = ok(
        dir.path(),
        GRAMMAR,
        &words,
        &[
            "--threads",
            "4",
            "--screen-first",
            "skip",
            "--max-words",
            "all",
        ],
    );
    assert_eq!(one, many);
    assert_eq!(one.iter().filter(|r| r[3] == "SCREENED").count(), 3000);
}

#[test]
fn the_analyses_sidecar_marks_screened_rows_and_changes_nothing_else() {
    for threads in ["1", "4"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jsonl");
        let analyses = path.to_str().unwrap();
        let flags = [
            "--threads",
            threads,
            "--analyses",
            analyses,
            "--morph-spans",
            "--rules-fired",
            "--analysis-facts",
        ];
        ok(dir.path(), GRAMMAR, WORDS, &flags);
        let plain = jsonl(&path);
        let mut with = flags.to_vec();
        with.extend(["--screen-first", "check"]);
        ok(dir.path(), GRAMMAR, WORDS, &with);
        assert_eq!(plain, jsonl(&path));
        let mut with = flags.to_vec();
        with.extend(["--screen-first", "skip"]);
        let (rows, _) = ok(dir.path(), GRAMMAR, WORDS, &with);
        let first = jsonl(&path);
        assert_eq!(first.len(), 7);
        for ((plain, first), row) in plain.iter().zip(first).zip(&rows) {
            let mut expected = plain.clone();
            if row[3] == "SCREENED" {
                expected["screened"] = serde_json::json!(true);
            }
            assert_eq!(expected, first);
        }
    }
}

#[test]
fn a_grammar_the_screen_refuses_is_parsed_in_full_with_one_warning() {
    {
        let grammar = refused_grammar();
        for threads in ["1", "4"] {
            let dir = tempfile::tempdir().unwrap();
            let (plain, _) = ok(dir.path(), &grammar, WORDS, &["--threads", threads]);
            let (first, err) = ok(
                dir.path(),
                &grammar,
                WORDS,
                &["--threads", threads, "--screen-first", "skip"],
            );
            assert_eq!(plain, first);
            assert_eq!(err.matches("warning: --screen-first").count(), 1, "{err}");
            assert!(err.contains("screened=0"), "{err}");
        }
    }
}

#[test]
fn check_mode_parses_everything_and_passes_when_the_screen_is_right() {
    for threads in ["1", "4"] {
        let dir = tempfile::tempdir().unwrap();
        let (plain, _) = ok(dir.path(), GRAMMAR, WORDS, &["--threads", threads]);
        let (check, err) = ok(
            dir.path(),
            GRAMMAR,
            WORDS,
            &["--threads", threads, "--screen-first", "check"],
        );
        assert_eq!(plain, check);
        assert!(
            err.contains("SCREENFIRST\tmode=check\twords=7\trejected=3\twrong=0"),
            "{err}"
        );
    }
}

#[test]
fn flags_whose_output_needs_the_parse_are_refused_by_name() {
    let dir = tempfile::tempdir().unwrap();
    let path = |n: &str| dir.path().join(n).to_str().unwrap().to_string();
    let (a, t, c, s, r) = (
        path("a.jsonl"),
        path("t.jsonl"),
        path("cache"),
        path("s.db"),
        path("r.jsonl"),
    );
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec!["--partials", "1"], "--partials"),
        (vec!["--guess"], "--guess"),
        (vec!["--guess=true"], "--guess"),
        (vec!["--trace-rejections", &t], "--trace-rejections"),
        (vec!["--stats"], "--stats"),
        (vec!["--cache", &s], "--cache"),
        (vec!["--stats-manifest", &s], "--stats-manifest"),
        (vec!["--retire", "x", "--retire-out", &r], "--retire"),
        (
            vec!["--analyses", &a, "--result-cache", &c],
            "--result-cache",
        ),
        (vec!["--cost-column"], "--cost-column"),
        (
            vec!["--remove-redundant-deletion-unapplications=false"],
            "--remove-redundant-deletion-unapplications=false",
        ),
        (vec!["--without", "x", "--cache-dir", &c], "--cache-dir"),
    ];
    for mode in ["skip", "check"] {
        for (extra, named) in &cases {
            let mut args = vec!["--screen-first", mode];
            args.extend(extra);
            let o = run_in(dir.path(), GRAMMAR, "kat\n", &args);
            let err = stderr(&o);
            assert_eq!(o.status.code(), Some(2), "{args:?}: {err}");
            assert!(
                err.contains("--screen-first") && err.contains(named),
                "{args:?}: {err}"
            );
        }
    }
    let o = run_in(dir.path(), GRAMMAR, "kat\n", &["--cache-dir", &c]);
    assert_eq!(o.status.code(), Some(2));
    assert!(stderr(&o).contains("--cache-dir requires --screen-first"));
    let o = run_in(dir.path(), GRAMMAR, "kat\n", &["--screen-first", "yes"]);
    assert_eq!(o.status.code(), Some(2), "{}", stderr(&o));
}

#[test]
fn screen_first_emits_numeric_work_columns_for_screened_and_parsed_rows() {
    for threads in ["1", "4"] {
        let dir = tempfile::tempdir().unwrap();
        let (plain, _) = ok(
            dir.path(),
            GRAMMAR,
            WORDS,
            &["--threads", threads, "--work-columns"],
        );
        let (skip, err) = ok(
            dir.path(),
            GRAMMAR,
            WORDS,
            &[
                "--threads",
                threads,
                "--screen-first",
                "skip",
                "--work-columns",
            ],
        );
        assert!(
            err.contains("SCREENFIRST\tmode=skip\twords=7\tscreened=3"),
            "{err}"
        );
        for (p, s) in plain.iter().zip(&skip) {
            assert_eq!(s.len(), 6, "expected 6 columns with --work-columns: {s:?}");
            assert_eq!(s[4], p[4], "signature of {}", s[1]);
            if s[3] == "SCREENED" {
                assert_eq!(
                    s[5], "0",
                    "SCREENED row must emit numeric 0 work_steps: {s:?}"
                );
            } else {
                assert_eq!(s, p, "parsed row must match plain --work-columns");
                let steps: usize = s[5].parse().expect("numeric work_steps");
                if s[3] == "ok" {
                    assert!(steps > 0, "ok row should have non-zero work_steps: {s:?}");
                }
            }
        }
        assert_eq!(skip.iter().filter(|r| r[3] == "SCREENED").count(), 3);
        let (check, err) = ok(
            dir.path(),
            GRAMMAR,
            WORDS,
            &[
                "--threads",
                threads,
                "--screen-first",
                "check",
                "--work-columns",
            ],
        );
        assert_eq!(plain, check, "check mode must match plain --work-columns");
        assert!(
            err.contains("SCREENFIRST\tmode=check\twords=7\trejected=3\twrong=0"),
            "{err}"
        );
    }
}

#[test]
fn guessing_turned_off_and_template_enforcement_are_allowed_and_agree() {
    let dir = tempfile::tempdir().unwrap();
    for extra in [
        vec!["--guess=false"],
        vec!["--always-enforce-final-templates=true"],
        vec!["--always-enforce-final-templates=false"],
        vec!["--engine", "hc"],
    ] {
        let mut check = vec!["--screen-first", "check"];
        check.extend(&extra);
        let (checked, _) = ok(dir.path(), GRAMMAR, WORDS, &check);
        let (plain, _) = ok(dir.path(), GRAMMAR, WORDS, &extra);
        assert_eq!(plain, checked, "{extra:?}");
    }
}

#[test]
fn a_diagnostic_environment_variable_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("grammar.xml"), GRAMMAR).unwrap();
    std::fs::write(dir.path().join("words.txt"), "kat\n").unwrap();
    for name in ["HC_RSL", "HC_STEP_STATS"] {
        let o = Command::new(BIN)
            .arg("batch")
            .arg(dir.path().join("grammar.xml"))
            .arg(dir.path().join("words.txt"))
            .args(["--threads", "1", "--screen-first", "skip"])
            .env(name, "off")
            .output()
            .unwrap();
        assert_eq!(o.status.code(), Some(2), "{}", stderr(&o));
        assert!(stderr(&o).contains(name), "{}", stderr(&o));
    }
}

#[test]
fn a_resumed_run_appends_the_same_rows() {
    let dir = tempfile::tempdir().unwrap();
    let flags = ["--threads", "1", "--screen-first", "skip"];
    let (whole, _) = ok(dir.path(), GRAMMAR, WORDS, &flags);
    let text = std::fs::read_to_string(dir.path().join("out.tsv")).unwrap();
    let head: String = text.lines().take(6).map(|l| format!("{l}\n")).collect();
    std::fs::write(dir.path().join("out.tsv"), head).unwrap();
    let mut resume = flags.to_vec();
    resume.extend(["--start", "3"]);
    let (resumed, _) = ok(dir.path(), GRAMMAR, WORDS, &resume);
    assert_eq!(whole, resumed);
}

#[test]
fn a_cache_dir_is_written_and_read_back_with_the_same_rows() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let flags = [
        "--screen-first",
        "skip",
        "--cache-dir",
        cache.to_str().unwrap(),
    ];
    let (cold, _) = ok(dir.path(), GRAMMAR, WORDS, &flags);
    assert!(std::fs::read_dir(&cache).unwrap().next().is_some());
    let (warm, _) = ok(dir.path(), GRAMMAR, WORDS, &flags);
    assert_eq!(cold, warm);
}

/// One template of three optional suffix slots; `task` fills them out of order and has no analysis.
const STAGE_GRAMMAR: &str =
    include_str!("../../pg-service/tests/data/screen-template-stage-grammar.xml");

fn stage_words(count: usize) -> String {
    (0..count)
        .map(|i| ["taks\n", "task\n", "ta\n"][i % 3])
        .collect()
}

/// Everything a run says of each word but `SCREENED`, which stands for a parse that found nothing.
fn signatures(rows: &[Vec<String>]) -> Vec<&str> {
    rows.iter().map(|r| r[4].as_str()).collect()
}

#[test]
fn the_template_stage_is_used_from_800_words_on_and_no_analysis_changes() {
    let dir = tempfile::tempdir().unwrap();
    for (count, screened, stage) in [(799, 0, "none (fewer than 800 words)"), (800, 267, "built")] {
        let words = stage_words(count);
        let (plain, _) = ok(dir.path(), STAGE_GRAMMAR, &words, &[]);
        let skip = ["--screen-first", "skip"];
        let (first, err) = ok(dir.path(), STAGE_GRAMMAR, &words, &skip);
        assert_eq!(signatures(&plain), signatures(&first));
        assert!(
            err.contains(&format!(
                "SCREENFIRST\tmode=skip\twords={count}\tscreened={screened}\ttemplate_stage={stage}\n"
            )),
            "{err}"
        );
        let check = ["--screen-first", "check"];
        let (checked, err) = ok(dir.path(), STAGE_GRAMMAR, &words, &check);
        assert_eq!(plain, checked);
        assert!(
            err.contains(&format!(
                "rejected={screened}\twrong=0\ttemplate_stage={stage}\n"
            )),
            "{err}"
        );
    }
}

#[test]
fn a_word_limit_below_800_keeps_the_plain_screen_on_a_long_list() {
    let dir = tempfile::tempdir().unwrap();
    let args = ["--screen-first", "skip", "--max-words", "799"];
    let (_, err) = ok(dir.path(), STAGE_GRAMMAR, &stage_words(900), &args);
    assert!(
        err.contains("\ttemplate_stage=none (fewer than 800 words)\n"),
        "{err}"
    );
}

#[test]
fn a_resumed_run_screens_as_the_run_it_resumes() {
    let dir = tempfile::tempdir().unwrap();
    let words = stage_words(900);
    let status = |rows: &[Vec<String>]| -> Vec<(String, String)> {
        rows.iter().map(|r| (r[0].clone(), r[3].clone())).collect()
    };
    let skip = ["--screen-first", "skip"];
    let (whole, _) = ok(dir.path(), STAGE_GRAMMAR, &words, &skip);
    let resume = ["--screen-first", "skip", "--start", "500"];
    let (both, err) = ok(dir.path(), STAGE_GRAMMAR, &words, &resume);
    let rest = &both[900..];
    assert!(err.contains("\ttemplate_stage=built\n"), "{err}");
    assert_eq!(rest.len(), 400);
    assert_eq!(status(rest), status(&whole[500..]));
}

#[test]
fn a_short_list_stays_plain_when_the_stage_is_in_the_cache_dir() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let flags = [
        "--screen-first",
        "skip",
        "--cache-dir",
        cache.to_str().unwrap(),
    ];
    let long = stage_words(800);
    let (cold, _) = ok(dir.path(), STAGE_GRAMMAR, &long, &flags);
    let (warm, err) = ok(dir.path(), STAGE_GRAMMAR, &long, &flags);
    assert_eq!(cold, warm);
    assert!(err.contains("\ttemplate_stage=built\n"), "{err}");
    let (_, err) = ok(dir.path(), STAGE_GRAMMAR, &stage_words(3), &flags);
    assert!(
        err.contains("\ttemplate_stage=none (fewer than 800 words)\n"),
        "{err}"
    );
}

#[test]
fn readings_histogram_counts_a_screened_word_as_no_reading() {
    let dir = tempfile::tempdir().unwrap();
    ok(
        dir.path(),
        GRAMMAR,
        "kat\ntak\n",
        &["--screen-first", "skip"],
    );
    let o = Command::new(BIN)
        .arg("readings-histogram")
        .arg(dir.path().join("out.tsv"))
        .arg("--json")
        .output()
        .unwrap();
    assert!(o.status.success(), "{}", stderr(&o));
    let doc: Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(doc["words"], 2, "{doc}");
    assert_eq!(
        doc["readings"],
        serde_json::json!([{"readings": 0, "words": 1}, {"readings": 1, "words": 1}])
    );
}

fn statuses(rows: &[Vec<String>]) -> Vec<&str> {
    rows.iter().map(|r| r[3].as_str()).collect()
}

#[test]
fn a_word_limit_parses_the_first_words_and_marks_the_rest() {
    for threads in ["1", "4"] {
        let dir = tempfile::tempdir().unwrap();
        let (plain, plain_err) = ok(dir.path(), GRAMMAR, WORDS, &["--threads", threads]);
        let (all, all_err) = ok(
            dir.path(),
            GRAMMAR,
            WORDS,
            &["--threads", threads, "--max-words", "all"],
        );
        assert_eq!(plain, all);
        assert!(
            plain_err
                .ends_with("MAXWORDS\tlimit=1000\twords=7\tparsed=7\tscreened=0\tnotParsed=0\n"),
            "{plain_err}"
        );
        assert!(!all_err.contains("MAXWORDS"));
        for n in ["7", "100"] {
            let (rows, err) = ok(
                dir.path(),
                GRAMMAR,
                WORDS,
                &["--threads", threads, "--max-words", n],
            );
            assert_eq!(plain, rows, "--max-words {n}");
            assert!(
                err.ends_with(&format!(
                    "MAXWORDS\tlimit={n}\twords=7\tparsed=7\tscreened=0\tnotParsed=0\n"
                )),
                "{err}"
            );
        }
        let (rows, err) = ok(
            dir.path(),
            GRAMMAR,
            WORDS,
            &["--threads", threads, "--max-words", "3"],
        );
        assert_eq!(rows[..3], plain[..3]);
        assert_eq!(rows.len(), 7);
        for (row, plain) in rows.iter().zip(&plain).skip(3) {
            assert_eq!(row[..2], plain[..2]);
            assert_eq!(row[2..], ["_", "NOTPARSED", "-"]);
        }
        assert!(
            err.ends_with("MAXWORDS\tlimit=3\twords=7\tparsed=3\tscreened=0\tnotParsed=4\n"),
            "{err}"
        );
        assert!(
            err.contains("batch complete: 2 words parsed (1 skipped)"),
            "{err}"
        );
    }
}

#[test]
fn a_screened_word_does_not_count_toward_the_limit() {
    for threads in ["1", "4"] {
        let dir = tempfile::tempdir().unwrap();
        let flags = ["--threads", threads, "--screen-first", "skip"];
        let mut limited = flags.to_vec();
        limited.extend(["--max-words", "2"]);
        let (rows, err) = ok(dir.path(), GRAMMAR, WORDS, &limited);
        assert_eq!(
            statuses(&rows),
            [
                "ok",
                "SCREENED",
                "SKIPPED",
                "NOTPARSED",
                "NOTPARSED",
                "NOTPARSED",
                "NOTPARSED"
            ],
            "{err}"
        );
        assert!(
            err.contains("SCREENFIRST\tmode=skip\twords=3\tscreened=1\ttemplate_stage=none (fewer than 800 words)\n"),
            "{err}"
        );
        assert!(
            err.ends_with("MAXWORDS\tlimit=2\twords=7\tparsed=2\tscreened=1\tnotParsed=4\n"),
            "{err}"
        );

        let rejected_first = "tak\nakt\nKat\nkat\nk\u{e9}\n";
        let mut limited = flags.to_vec();
        limited.extend(["--max-words", "1"]);
        let (rows, err) = ok(dir.path(), GRAMMAR, rejected_first, &limited);
        assert_eq!(
            statuses(&rows),
            ["SCREENED", "SCREENED", "SCREENED", "ok", "NOTPARSED"],
            "{err}"
        );
    }
}

#[test]
fn a_long_limited_list_gives_the_same_rows_on_one_and_many_threads() {
    let words: String = (0..6000)
        .map(|i| ["kat\n", "tak\n", "k\u{e9}\n", "kkk\n"][i % 4])
        .collect();
    let dir = tempfile::tempdir().unwrap();
    for screen in [&[][..], &["--screen-first", "skip"][..]] {
        let run = |threads| {
            let mut flags = vec!["--threads", threads, "--max-words", "1500"];
            flags.extend(screen);
            ok(dir.path(), GRAMMAR, &words, &flags).0
        };
        let one = run("1");
        assert_eq!(one, run("4"), "{screen:?}");
        let parsed = one
            .iter()
            .filter(|r| r[3] != "SCREENED" && r[3] != "NOTPARSED")
            .count();
        assert_eq!(parsed, 1500, "{screen:?}");
    }
}

#[test]
fn a_word_not_parsed_is_marked_in_the_sidecar_and_is_no_failure() {
    for threads in ["1", "4"] {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("a.jsonl");
        let flags = [
            "--threads",
            threads,
            "--analyses",
            path.to_str().unwrap(),
            "--query-fields",
            "--rules-fired",
            "--max-words",
            "1",
        ];
        ok(dir.path(), GRAMMAR, "kat\ntak\n", &flags);
        let rows = jsonl(&path);
        assert!(rows[0].get("notParsed").is_none(), "{}", rows[0]);
        assert_eq!(rows[0]["readingCount"], 1);
        assert_eq!(
            rows[1],
            serde_json::json!({
                "schema": "pangloss.parse-analysis", "schemaVersion": 1, "index": 1,
                "word": "tak", "capped": false, "timedOut": false, "invalidShape": false,
                "analyses": [], "unavailable": [], "notParsed": true,
            })
        );
        let o = Command::new(BIN)
            .arg("readings-histogram")
            .arg(dir.path().join("out.tsv"))
            .arg("--json")
            .output()
            .unwrap();
        assert!(o.status.success(), "{}", stderr(&o));
        let doc: Value = serde_json::from_slice(&o.stdout).unwrap();
        assert_eq!(doc["notOk"], serde_json::json!({"NOTPARSED": 1}), "{doc}");
    }
}

#[test]
fn a_resumed_limited_run_counts_from_the_first_word() {
    for screen in [&[][..], &["--screen-first", "skip"][..]] {
        for threads in ["1", "4"] {
            let dir = tempfile::tempdir().unwrap();
            let mut flags = vec!["--threads", threads, "--max-words", "2"];
            flags.extend(screen);
            let (whole, _) = ok(dir.path(), GRAMMAR, WORDS, &flags);
            for start in [1, 3, 5] {
                let text = std::fs::read_to_string(dir.path().join("out.tsv")).unwrap();
                let head: String = text
                    .lines()
                    .filter(|l| !l.ends_with("\tSTARTED"))
                    .take(start)
                    .map(|l| format!("{l}\n"))
                    .collect();
                std::fs::write(dir.path().join("out.tsv"), head).unwrap();
                let start = start.to_string();
                let mut resume = flags.clone();
                resume.extend(["--start", start.as_str()]);
                let (resumed, err) = ok(dir.path(), GRAMMAR, WORDS, &resume);
                assert_eq!(whole, resumed, "start {start} {screen:?}");
                let words = 7 - start.parse::<usize>().unwrap();
                assert!(err.contains(&format!("\twords={words}\tparsed=")), "{err}");
            }
        }
    }
}

#[test]
fn a_bad_limit_or_a_combination_it_cannot_serve_is_refused() {
    let dir = tempfile::tempdir().unwrap();
    for bad in ["0", "-1", "1.5", "ten", "ALL", ""] {
        let value = format!("--max-words={bad}");
        let o = run_in(dir.path(), GRAMMAR, "kat\n", &[&value]);
        assert_eq!(o.status.code(), Some(2), "{bad:?}: {}", stderr(&o));
        assert!(stderr(&o).contains("--max-words"), "{}", stderr(&o));
    }
    assert!(!dir.path().join("out.tsv").exists());
    let path = |n: &str| dir.path().join(n).to_str().unwrap().to_string();
    let (a, t, c, s, r) = (
        path("a.jsonl"),
        path("t.jsonl"),
        path("cache"),
        path("s.db"),
        path("r.jsonl"),
    );
    let cases: Vec<(Vec<&str>, &str)> = vec![
        (vec!["--screen-first", "check"], "--screen-first check"),
        (vec!["--trace-rejections", &t], "--trace-rejections"),
        (vec!["--stats"], "--stats"),
        (vec!["--cache", &s], "--cache"),
        (vec!["--stats-manifest", &s], "--stats-manifest"),
        (vec!["--retire", "x", "--retire-out", &r], "--retire"),
        (
            vec!["--analyses", &a, "--result-cache", &c],
            "--result-cache",
        ),
        (vec!["--cost-column"], "--cost-column"),
        (vec!["--work-columns"], "--work-columns"),
    ];
    for (extra, named) in &cases {
        let mut args = vec!["--max-words", "1"];
        args.extend(extra);
        let o = run_in(dir.path(), GRAMMAR, "kat\n", &args);
        let err = stderr(&o);
        assert_eq!(o.status.code(), Some(2), "{args:?}: {err}");
        assert!(
            err.contains("--max-words") && err.contains(named),
            "{args:?}: {err}"
        );
    }
    let cached = ["--analyses", &a, "--result-cache", &c];
    let mut all = cached.to_vec();
    all.extend(["--max-words", "all"]);
    ok(dir.path(), GRAMMAR, "kat\n", &cached);
    let (_, err) = ok(dir.path(), GRAMMAR, "kat\n", &all);
    assert!(err.contains("hit_rows=1"), "`all` keys as no flag: {err}");
}

#[test]
fn a_limit_at_the_screen_block_boundary_keeps_the_rows_of_a_full_run() {
    let words: String = (0..3000)
        .map(|i| ["kat\n", "tak\n", "k\u{e9}\n", "kkk\n"][i % 4])
        .collect();
    let dir = tempfile::tempdir().unwrap();
    for screen in [&[][..], &["--screen-first", "skip"][..]] {
        let mut full_flags = vec!["--max-words", "all"];
        full_flags.extend(screen);
        let (full, _) = ok(dir.path(), GRAMMAR, &words, &full_flags);
        for limit in [1023, 1024, 1025] {
            let value = limit.to_string();
            let mut flags = vec!["--max-words", value.as_str()];
            flags.extend(screen);
            let (rows, _) = ok(dir.path(), GRAMMAR, &words, &flags);
            let cut = full
                .iter()
                .enumerate()
                .filter(|(_, r)| r[3] != "SCREENED")
                .nth(limit - 1)
                .map(|(i, _)| i + 1)
                .unwrap();
            assert_eq!(rows.len(), full.len());
            assert_eq!(rows[..cut], full[..cut], "{limit} {screen:?}");
            assert!(
                rows[cut..].iter().all(|r| r[3] == "NOTPARSED"),
                "{limit} {screen:?}"
            );
        }
    }
}

#[test]
fn partials_and_guessing_apply_to_the_words_within_the_limit() {
    for (grammar, flag) in [
        (GRAMMAR.to_string(), "--partials=1"),
        (pattern_grammar(), "--guess"),
    ] {
        for threads in ["1", "4"] {
            let dir = tempfile::tempdir().unwrap();
            let words = "tak\ntaak\nkat\ntaaak\n";
            let flags = ["--threads", threads, flag];
            let (full, _) = ok(dir.path(), &grammar, words, &flags);
            let mut limited = flags.to_vec();
            limited.extend(["--max-words", "2"]);
            let (rows, err) = ok(dir.path(), &grammar, words, &limited);
            assert_eq!(rows[..2], full[..2], "{flag}");
            for row in &rows[2..] {
                assert_eq!(row[3..5], ["NOTPARSED", "-"], "{flag}");
                assert_eq!(row.len(), 6, "{flag}");
            }
            assert!(err.contains("parsed=2\tscreened=0\tnotParsed=2"), "{err}");
        }
    }
}

/// Motif's Trial command, stopped part-way: every word with a row already has its analysis line, screened words included.
#[test]
fn a_killed_run_leaves_an_analysis_line_for_every_row() {
    for flags in [
        ["--work-columns", "--threads", "4"].as_slice(),
        &["--work-columns", "--threads", "1"],
        // Every word but the first is past the limit, so this stops inside the tail.
        &["--max-words", "1", "--threads", "4"],
    ] {
        killed_run_keeps_its_lines(flags);
    }
}

fn killed_run_keeps_its_lines(flags: &[&str]) {
    const READ_BEFORE_KILL: usize = 200;
    let dir = tempfile::tempdir().unwrap();
    std::fs::write(dir.path().join("grammar.xml"), GRAMMAR).unwrap();
    // The rows overfill the unread stdout pipe, so the run cannot finish before it is killed.
    let words = "kat\ntak\nk\u{e9}\nakt\n".repeat(10_000);
    std::fs::write(dir.path().join("words.txt"), &words).unwrap();
    let analyses = dir.path().join("analyses.jsonl");
    let mut command = Command::new(BIN);
    command
        .arg("batch")
        .arg(dir.path().join("grammar.xml"))
        .arg(dir.path().join("words.txt"))
        .args(["--screen-first", "skip"])
        .args(flags)
        .arg("--analyses")
        .arg(&analyses)
        .stdout(Stdio::piped())
        .stderr(Stdio::null());
    if cfg!(unix) {
        command.args(["--out", "/dev/stdout"]);
    }
    let mut child = command.spawn().unwrap();
    let mut stdout = BufReader::new(child.stdout.take().unwrap());
    let mut rows = String::new();
    for _ in 0..READ_BEFORE_KILL {
        assert!(
            stdout.read_line(&mut rows).unwrap() > 0,
            "the run ended early"
        );
    }
    child.kill().unwrap();
    child.wait().unwrap();
    stdout.read_to_string(&mut rows).unwrap();

    let written = std::fs::read_to_string(&analyses).unwrap();
    let lines: std::collections::HashMap<u64, Value> = written
        .split_inclusive('\n')
        .filter(|line| line.ends_with('\n'))
        .map(|line| serde_json::from_str::<Value>(line).unwrap())
        .map(|row| (row["index"].as_u64().unwrap(), row))
        .collect();
    let (mut checked, mut screened) = (0, 0);
    for row in rows.split_inclusive('\n').filter(|row| row.ends_with('\n')) {
        let mut fields = row.split('\t');
        let index: u64 = fields.next().unwrap().parse().unwrap();
        let word = fields.next().unwrap();
        // `--threads 1` announces a word before parsing it.
        if fields.next() == Some("STARTED\n") {
            continue;
        }
        let line = lines
            .get(&index)
            .unwrap_or_else(|| panic!("row {index} has no analysis line"));
        assert_eq!(line["word"], word);
        checked += 1;
        screened += usize::from(line["screened"] == true || line["notParsed"] == true);
    }
    assert!(
        (READ_BEFORE_KILL / 2..40_000).contains(&checked),
        "{flags:?}: {checked}"
    );
    assert!(
        screened > 0 && screened < checked,
        "{flags:?}: {screened} of {checked}"
    );
}

/// A sidecar that cannot be written must stop each row before it reaches the TSV.
#[cfg(target_os = "linux")]
#[test]
fn a_row_is_not_written_when_its_analysis_line_cannot_be() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let cache = cache.to_str().unwrap();
    for flags in [
        ["--threads", "1"].as_slice(),
        &["--threads", "1", "--no-flush"],
        &["--threads", "4"],
        &["--result-cache", cache],
    ] {
        // `run_in` names the TSV `out.tsv`.
        let output = run_in(
            dir.path(),
            GRAMMAR,
            "kat\n",
            &[flags, &["--analyses", "/dev/full"]].concat(),
        );
        let stderr = stderr(&output);
        assert!(!output.status.success(), "{flags:?}");
        assert!(stderr.contains("/dev/full"), "{flags:?}: {stderr}");
        let rows = std::fs::read_to_string(dir.path().join("out.tsv")).unwrap_or_default();
        let finished: Vec<&str> = rows.lines().filter(|r| !r.ends_with("STARTED")).collect();
        assert!(finished.is_empty(), "{flags:?}: {finished:?}");
    }
}

#[test]
fn omitted_max_words_defaults_to_1000_and_marks_rest_notparsed() {
    let words: String = (0..1005).map(|_| "kat\n").collect();
    let dir = tempfile::tempdir().unwrap();
    let (rows, err) = ok(dir.path(), GRAMMAR, &words, &["--threads", "1"]);
    assert_eq!(rows.len(), 1005);
    assert!(rows[..1000].iter().all(|r| r[3] == "ok"));
    assert!(rows[1000..].iter().all(|r| r[3] == "NOTPARSED"));
    assert!(
        err.ends_with("MAXWORDS\tlimit=1000\twords=1005\tparsed=1000\tscreened=0\tnotParsed=5\n"),
        "{err}"
    );
}

#[test]
fn omitted_max_words_stays_all_for_full_list_flags() {
    let words: String = (0..1005).map(|_| "kat\n").collect();
    let dir = tempfile::tempdir().unwrap();
    let analyses = dir.path().join("a.jsonl");
    let cache = dir.path().join("cache");
    let cases: Vec<Vec<&str>> = vec![
        vec!["--stats"],
        vec!["--work-columns"],
        vec!["--screen-first", "check"],
    ];
    for flags in cases {
        let (rows, err) = ok(dir.path(), GRAMMAR, &words, &flags);
        assert_eq!(rows.len(), 1005, "{flags:?}");
        assert!(
            rows.iter().all(|r| r[3] != "NOTPARSED"),
            "{flags:?}: default limit must stay all"
        );
        assert!(!err.contains("MAXWORDS"), "{flags:?}: {err}");
    }

    // Distinct words ensure result-cache misses exceed 1,000 instead of deduplicating to 1.
    let alphabet = ['a', 't', 'k', 'K', 'é'];
    let distinct: String = (0..1005)
        .map(|mut n| {
            let mut w = String::with_capacity(6);
            for _ in 0..5 {
                w.push(alphabet[n % alphabet.len()]);
                n /= alphabet.len();
            }
            w.push('\n');
            w
        })
        .collect();
    let cache_flags = [
        "--analyses",
        analyses.to_str().unwrap(),
        "--result-cache",
        cache.to_str().unwrap(),
    ];
    let (rows, err) = ok(dir.path(), GRAMMAR, &distinct, &cache_flags);
    assert_eq!(rows.len(), 1005, "{cache_flags:?}");
    assert!(
        rows.iter().all(|r| r[3] != "NOTPARSED"),
        "{cache_flags:?}: default limit must stay all"
    );
    assert!(!err.contains("MAXWORDS"), "{cache_flags:?}: {err}");
}

fn cache_entries_with_ext(cache_dir: &Path, ext: &str) -> Vec<std::path::PathBuf> {
    let mut entries: Vec<std::path::PathBuf> = std::fs::read_dir(cache_dir)
        .unwrap()
        .flatten()
        .map(|e| e.path())
        .filter(|p| p.extension().is_some_and(|e| e == ext))
        .collect();
    entries.sort();
    entries
}

#[test]
fn zero_reject_skip_requires_1000_screened_words_and_zero_rejections() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let skip_flags = [
        "--screen-first",
        "skip",
        "--cache-dir",
        cache.to_str().unwrap(),
    ];

    // 999 accepted words stay below the threshold and write no stats record.
    let (_, err) = ok(dir.path(), GRAMMAR, &"kat\n".repeat(999), &skip_flags);
    assert!(!err.contains("status=skippedZeroReject"), "{err}");
    assert!(cache_entries_with_ext(&cache, "pgss").is_empty());

    // 1000 unsegmentable (shape.invalid) words are excluded from words_screened and write no stats record.
    let (_, err) = ok(dir.path(), GRAMMAR, &"kax\n".repeat(1000), &skip_flags);
    assert!(!err.contains("status=skippedZeroReject"), "{err}");
    assert!(cache_entries_with_ext(&cache, "pgss").is_empty());
    let (rows_after_999, err) = ok(dir.path(), GRAMMAR, "kat\ntak\n", &skip_flags);
    assert_eq!(statuses(&rows_after_999), ["ok", "SCREENED"], "{err}");
    assert!(!err.contains("status=skippedZeroReject"), "{err}");

    // 1000 words with 1 rejection write a non-skipping stats record.
    let mut with_reject = "kat\n".repeat(999);
    with_reject.push_str("tak\n");
    let (rows_with_reject, err) = ok(dir.path(), GRAMMAR, &with_reject, &skip_flags);
    assert_eq!(rows_with_reject[999][3], "SCREENED", "{err}");
    assert_eq!(cache_entries_with_ext(&cache, "pgss").len(), 1);
    let (after_reject, err) = ok(dir.path(), GRAMMAR, "kat\ntak\n", &skip_flags);
    assert_eq!(statuses(&after_reject), ["ok", "SCREENED"], "{err}");
    assert!(!err.contains("status=skippedZeroReject"), "{err}");

    // 1000 accepted words with 0 rejections trigger skipping on the next skip run.
    let (_, err) = ok(dir.path(), GRAMMAR, &"kat\n".repeat(1000), &skip_flags);
    assert!(!err.contains("status=skippedZeroReject"), "{err}");
    let pgss = cache_entries_with_ext(&cache, "pgss");
    assert_eq!(pgss.len(), 1);
    let stats_json: Value = serde_json::from_slice(&std::fs::read(&pgss[0]).unwrap()).unwrap();
    assert_eq!(
        stats_json,
        serde_json::json!({"version": 1, "words_screened": 1000, "words_rejected": 0})
    );

    // Delete .pgcl and .pgsr to prove the next skip run neither loads nor rebuilds the screen.
    for ext in ["pgcl", "pgsr"] {
        for path in cache_entries_with_ext(&cache, ext) {
            std::fs::remove_file(path).unwrap();
        }
    }
    let (plain_rows, _) = ok(dir.path(), GRAMMAR, "kat\ntak\n", &[]);
    let (skipped_rows, err) = ok(dir.path(), GRAMMAR, "kat\ntak\n", &skip_flags);
    assert!(
        err.contains("SCREENFIRST\tmode=skip\twords=2\tscreened=0\tstatus=skippedZeroReject\ttemplate_stage=none"),
        "{err}"
    );
    assert!(cache_entries_with_ext(&cache, "pgcl").is_empty());
    assert!(cache_entries_with_ext(&cache, "pgsr").is_empty());
    assert_eq!(statuses(&skipped_rows), ["ok", "ok"], "{err}");
    assert_eq!(skipped_rows, plain_rows, "{err}");
}

#[test]
fn zero_reject_skip_is_ignored_by_check_mode_corrupt_stats_and_changed_grammar() {
    let dir = tempfile::tempdir().unwrap();
    let cache = dir.path().join("cache");
    let skip_flags = [
        "--screen-first",
        "skip",
        "--cache-dir",
        cache.to_str().unwrap(),
    ];
    let check_flags = [
        "--screen-first",
        "check",
        "--cache-dir",
        cache.to_str().unwrap(),
    ];

    ok(dir.path(), GRAMMAR, &"kat\n".repeat(1000), &skip_flags);
    let pgss_path = cache_entries_with_ext(&cache, "pgss")[0].clone();

    // Changed grammar bytes invalidate the key so the old record is ignored.
    let changed = GRAMMAR.replace("ScreenFirstTest", "ScreenFirstTestChanged");
    let (changed_rows, err) = ok(dir.path(), &changed, "kat\ntak\n", &skip_flags);
    assert_eq!(statuses(&changed_rows), ["ok", "SCREENED"], "{err}");
    assert!(!err.contains("status=skippedZeroReject"), "{err}");

    // Explicit --screen-first check ignores the skip record and updates it on rejection.
    let (plain_rows, _) = ok(dir.path(), GRAMMAR, "kat\ntak\n", &[]);
    let (checked_rows, err) = ok(dir.path(), GRAMMAR, "kat\ntak\n", &check_flags);
    assert_eq!(statuses(&checked_rows), ["ok", "ok"], "{err}");
    assert_eq!(checked_rows, plain_rows, "{err}");
    assert!(
        err.contains("SCREENFIRST\tmode=check\twords=2\trejected=1\twrong=0"),
        "{err}"
    );
    let (after_check, err) = ok(dir.path(), GRAMMAR, "kat\ntak\n", &skip_flags);
    assert_eq!(statuses(&after_check), ["ok", "SCREENED"], "{err}");
    assert!(!err.contains("status=skippedZeroReject"), "{err}");

    // Corrupt stats record falls back cleanly and builds normally.
    std::fs::write(&pgss_path, b"{not valid json").unwrap();
    let (after_corrupt, err) = ok(dir.path(), GRAMMAR, "kat\ntak\n", &skip_flags);
    assert_eq!(statuses(&after_corrupt), ["ok", "SCREENED"], "{err}");
    assert!(!err.contains("status=skippedZeroReject"), "{err}");
}
