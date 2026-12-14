//! Tests `--retire` and `--without` against a real parse of the grammar with the entries deleted.
use super::*;

/// The words a conformance `words.yaml` lists, in order.
fn fixture_words(fixture: &pg_conformance_fixtures::FixtureRef) -> Vec<String> {
    fs::read_to_string(fixture.words_yaml_path())
        .expect("read words.yaml")
        .lines()
        .filter_map(|line| line.trim_start().strip_prefix("- word:"))
        .map(|w| w.trim().trim_matches('"').to_string())
        .collect()
}

fn retire_report(
    tag: &str,
    grammar: &std::path::Path,
    words: &[String],
    ids: &str,
) -> Result<Vec<serde_json::Value>, String> {
    let dir = scratch_dir(tag);
    let words_path = dir.join("words.txt");
    let out = dir.join("report.jsonl");
    fs::write(&words_path, words.join("\n")).expect("write words");
    let args: Vec<String> = [
        grammar.to_str().unwrap(),
        words_path.to_str().unwrap(),
        "--out",
        dir.join("out.tsv").to_str().unwrap(),
        "--retire",
        ids,
        "--retire-out",
        out.to_str().unwrap(),
        "--threads",
        "2",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    run_batch(&args)?;
    Ok(fs::read_to_string(out)
        .expect("read report")
        .lines()
        .map(|l| serde_json::from_str(l).expect("report row"))
        .collect())
}

/// The readings of each word, as sorted morph-list strings, from a plain `--analyses` run.
fn analysed_readings(
    tag: &str,
    grammar: &std::path::Path,
    words: &[String],
) -> Result<Vec<std::collections::BTreeSet<String>>, String> {
    let dir = scratch_dir(tag);
    let words_path = dir.join("words.txt");
    let analyses = dir.join("analyses.jsonl");
    fs::write(&words_path, words.join("\n")).expect("write words");
    let args: Vec<String> = [
        grammar.to_str().unwrap(),
        words_path.to_str().unwrap(),
        "--out",
        dir.join("out.tsv").to_str().unwrap(),
        "--analyses",
        analyses.to_str().unwrap(),
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    run_batch(&args)?;
    Ok(fs::read_to_string(analyses)
        .expect("read analyses")
        .lines()
        .map(|l| {
            let row: serde_json::Value = serde_json::from_str(l).unwrap();
            assert_eq!(row["unavailable"], serde_json::json!([]), "{row}");
            row["analyses"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a["morphs"].to_string())
                .collect()
        })
        .collect())
}

/// The snapshot of `grammar` with the named entries or allomorphs deleted by this test's own loop, written as a snapshot `.json`.
fn grammar_copy_without(grammar: &std::path::Path, ids: &[&str]) -> std::path::PathBuf {
    let mut snapshot = if grammar.extension().is_some_and(|e| e == "json") {
        pg_snapshot::Snapshot::from_json(&fs::read_to_string(grammar).unwrap()).unwrap()
    } else {
        pg_fwdata::import_file_lean(grammar).unwrap().0
    };
    let mut gone: Vec<String> = Vec::new();
    for entry in snapshot
        .lexicon
        .entries
        .iter()
        .filter(|e| ids.contains(&e.guid.as_str()))
    {
        gone.push(entry.guid.clone());
        gone.extend(entry.allomorphs.iter().map(|a| a.guid.clone()));
        gone.extend(entry.msas.iter().map(|m| m.guid().to_string()));
    }
    snapshot
        .lexicon
        .entries
        .retain(|e| !ids.contains(&e.guid.as_str()));
    for entry in &mut snapshot.lexicon.entries {
        gone.extend(
            entry
                .allomorphs
                .iter()
                .filter(|a| ids.contains(&a.guid.as_str()))
                .map(|a| a.guid.clone()),
        );
        entry.allomorphs.retain(|a| !ids.contains(&a.guid.as_str()));
    }
    // FieldWorks deleting an item removes it from every ad hoc prohibition, and a prohibition left without a key or other item goes too.
    snapshot.morphology.adhoc_prohibitions.retain_mut(|rule| {
        let (primary, others) = match rule {
            pg_snapshot::AdhocProhibition::Allomorph {
                primary, others, ..
            }
            | pg_snapshot::AdhocProhibition::Morpheme {
                primary, others, ..
            } => (primary, others),
        };
        others.retain(|o| !gone.contains(o));
        !gone.contains(primary) && !others.is_empty()
    });
    let path = scratch_dir("retire-oracle-copy").join("without.json");
    fs::write(&path, snapshot.to_json()).unwrap();
    path
}

/// `--retire` against a real parse of a grammar copy with the ids deleted: every row must match exactly.
fn assert_retire_matches_deleted_copy(
    tag: &str,
    grammar: &std::path::Path,
    words: &[String],
    ids: &[&str],
) -> Vec<serde_json::Value> {
    let baseline = analysed_readings(tag, grammar, words).expect("baseline parse");
    let copy = grammar_copy_without(grammar, ids);
    let deleted = analysed_readings(tag, &copy, words)
        .unwrap_or_else(|e| panic!("{tag} {ids:?}: deleted copy failed: {e}"));
    let report = retire_report(tag, grammar, words, &ids.join(","))
        .unwrap_or_else(|e| panic!("{tag} {ids:?}: --retire failed: {e}"));
    assert_eq!(report.len(), words.len());
    for (i, row) in report.iter().enumerate() {
        let lost: Vec<_> = baseline[i].difference(&deleted[i]).cloned().collect();
        let gained: Vec<_> = deleted[i].difference(&baseline[i]).cloned().collect();
        let expected = match (lost.is_empty(), gained.is_empty()) {
            (true, true) => "unchanged",
            (true, false) => "gained",
            (false, false) => "changed",
            (false, true) if deleted[i].is_empty() => "lost",
            (false, true) => "reduced",
        };
        let readings = |key: &str| -> std::collections::BTreeSet<String> {
            row[key]
                .as_array()
                .unwrap()
                .iter()
                .map(|r| r["morphs"].to_string())
                .collect()
        };
        let ctx = format!("{tag} retire {ids:?} word {}: {row}", words[i]);
        assert_eq!(row["status"], expected, "{ctx}");
        assert_eq!(row["baselineReadings"], baseline[i].len(), "{ctx}");
        assert_eq!(row["retiredReadings"], deleted[i].len(), "{ctx}");
        assert_eq!(readings("lost"), lost.into_iter().collect(), "{ctx}");
        assert_eq!(readings("gained"), gained.into_iter().collect(), "{ctx}");
    }
    report
}

#[test]
fn retire_matches_a_real_parse_with_each_entry_deleted() {
    for name in [
        "adhoc-prohibition-affix-environment-copies",
        "adhoc-prohibition-variant-msa-copies",
    ] {
        let fixture = pg_conformance_fixtures::require_fixture("edge-cases", name);
        let project = fixture.dir.join("fieldworks").join("project.fwdata");
        let words = fixture_words(&fixture);
        assert!(!words.is_empty(), "{name}");
        let entries: Vec<String> = pg_fwdata::import_file_lean(&project)
            .unwrap()
            .0
            .lexicon
            .entries
            .iter()
            .map(|e| e.guid.clone())
            .collect();
        let mut changed = 0;
        for entry in &entries {
            let report = assert_retire_matches_deleted_copy(name, &project, &words, &[entry]);
            changed += report.iter().filter(|r| r["status"] != "unchanged").count();
        }
        let both: Vec<&str> = entries.iter().take(2).map(String::as_str).collect();
        assert_retire_matches_deleted_copy(name, &project, &words, &both);
        assert!(
            changed > 0,
            "{name}: retiring entries should change some word"
        );
    }
}

#[test]
fn retire_reports_lost_words_with_the_retired_entry_as_cause() {
    let fixture = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "adhoc-prohibition-variant-msa-copies",
    );
    let project = fixture.dir.join("fieldworks").join("project.fwdata");
    let words = fixture_words(&fixture);
    let entries = pg_fwdata::import_file_lean(&project)
        .unwrap()
        .0
        .lexicon
        .entries;
    let mut lost = 0;
    for entry in &entries {
        let rows = retire_report("retire-cause", &project, &words, &entry.guid).unwrap();
        for row in rows.iter().filter(|r| r["status"] == "lost") {
            lost += 1;
            assert_eq!(row["cause"]["kind"], "no-alternative-reading", "{row}");
            assert_eq!(
                row["cause"]["via"],
                serde_json::json!([entry.guid]),
                "{row}"
            );
            assert_eq!(row["reparsed"], true);
        }
    }
    assert!(lost > 0, "some retired entry must strand a word");
}

/// A snapshot whose one two-allomorph stem has an earlier allomorph that blocks the later one at the end of a word.
fn blocked_allomorph_snapshot() -> std::path::PathBuf {
    let source = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../pg-fwdata/tests/data/fixture.fwdata");
    let mut snapshot = pg_fwdata::import_file_lean(&source).unwrap().0;
    snapshot
        .phonology
        .environments
        .push(pg_snapshot::Environment {
            guid: "00000000-0000-0000-0000-0000000000e1".into(),
            name: "wordFinal".into(),
            representation: "/_#".into(),
        });
    let entry = snapshot
        .lexicon
        .entries
        .iter_mut()
        .find(|e| e.guid.ends_with("0030"))
        .expect("the bare stem entry");
    let mut earlier = entry.allomorphs[0].clone();
    earlier.guid = "00000000-0000-0000-0000-0000000000e2".into();
    earlier.environments = vec!["00000000-0000-0000-0000-0000000000e1".into()];
    for ws in &mut earlier.forms {
        ws.form = "tta".into();
    }
    for ws in &mut entry.allomorphs[0].forms {
        ws.form = "dda".into();
    }
    entry.allomorphs.insert(0, earlier);
    // The import's own findings (a dangling environment, a provisional letter) are not part of this synthetic grammar.
    snapshot.conversion_provenance = pg_snapshot::ConversionProvenance::synthetic();
    for entry in &mut snapshot.lexicon.entries {
        for allomorph in &mut entry.allomorphs {
            allomorph.environments.retain(|e| !e.ends_with("00ff"));
        }
    }
    let path = scratch_dir("retire-blocked").join("blocked.json");
    fs::write(&path, snapshot.to_json()).unwrap();
    path
}

#[test]
fn retire_of_an_earlier_allomorph_unblocks_the_later_one() {
    let grammar = blocked_allomorph_snapshot();
    let words: Vec<String> = ["tta", "dda"].iter().map(|s| s.to_string()).collect();
    let baseline = analysed_readings("retire-blocked-base", &grammar, &words).unwrap();
    assert_eq!(baseline[0].len(), 1, "the earlier allomorph parses tta");
    assert_eq!(baseline[1].len(), 0, "the earlier allomorph blocks dda");
    let report = assert_retire_matches_deleted_copy(
        "retire-blocked",
        &grammar,
        &words,
        &["00000000-0000-0000-0000-0000000000e2"],
    );
    assert_eq!(report[0]["status"], "lost");
    assert_eq!(
        report[0]["cause"]["via"],
        serde_json::json!(["00000000-0000-0000-0000-0000000000e2"])
    );
    assert_eq!(report[1]["status"], "gained");
    assert_eq!(report[1]["reparsed"], true);
}

#[test]
fn retire_refuses_what_it_cannot_evaluate() {
    let fixture = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "adhoc-prohibition-variant-msa-copies",
    );
    let project = fixture.dir.join("fieldworks").join("project.fwdata");
    let words = vec!["da".to_string()];
    let err = retire_report("retire-unknown", &project, &words, "no-such-guid").unwrap_err();
    assert!(err.contains("neither an entry nor an allomorph"), "{err}");
    let err = retire_report("retire-xml", &fixture.grammar_path(), &words, "x").unwrap_err();
    assert!(err.contains("entry guids"), "{err}");
}

/// The readings of each word from `batch --without <ids> --analyses`, in the shape `analysed_readings` returns.
fn without_readings(
    tag: &str,
    grammar: &std::path::Path,
    words: &[String],
    ids: &str,
) -> Result<Vec<std::collections::BTreeSet<String>>, String> {
    let dir = scratch_dir(tag);
    let words_path = dir.join("words.txt");
    let analyses = dir.join("analyses.jsonl");
    fs::write(&words_path, words.join("\n")).expect("write words");
    let args: Vec<String> = [
        grammar.to_str().unwrap(),
        words_path.to_str().unwrap(),
        "--out",
        dir.join("out.tsv").to_str().unwrap(),
        "--analyses",
        analyses.to_str().unwrap(),
        "--without",
        ids,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    run_batch(&args)?;
    Ok(fs::read_to_string(analyses)
        .expect("read analyses")
        .lines()
        .map(|l| {
            let row: serde_json::Value = serde_json::from_str(l).unwrap();
            row["analyses"]
                .as_array()
                .unwrap()
                .iter()
                .map(|a| a["morphs"].to_string())
                .collect()
        })
        .collect())
}

#[test]
fn batch_without_matches_a_real_parse_with_each_entry_deleted() {
    for name in [
        "adhoc-prohibition-affix-environment-copies",
        "adhoc-prohibition-variant-msa-copies",
    ] {
        let fixture = pg_conformance_fixtures::require_fixture("edge-cases", name);
        let project = fixture.dir.join("fieldworks").join("project.fwdata");
        let words = fixture_words(&fixture);
        assert!(!words.is_empty(), "{name}");
        let baseline = analysed_readings(name, &project, &words).expect("baseline parse");
        let entries: Vec<String> = pg_fwdata::import_file_lean(&project)
            .unwrap()
            .0
            .lexicon
            .entries
            .iter()
            .map(|e| e.guid.clone())
            .collect();
        let mut changed = 0;
        let mut sets: Vec<Vec<&str>> = entries.iter().map(|e| vec![e.as_str()]).collect();
        sets.push(entries.iter().take(2).map(String::as_str).collect());
        for ids in sets {
            let copy = grammar_copy_without(&project, &ids);
            let deleted = analysed_readings(name, &copy, &words)
                .unwrap_or_else(|e| panic!("{name} {ids:?}: deleted copy failed: {e}"));
            let without = without_readings(name, &project, &words, &ids.join(","))
                .unwrap_or_else(|e| panic!("{name} {ids:?}: --without failed: {e}"));
            assert_eq!(without, deleted, "{name} --without {ids:?}");
            changed += without
                .iter()
                .zip(&baseline)
                .filter(|(a, b)| a != b)
                .count();
        }
        assert!(
            changed > 0,
            "{name}: leaving entries out should change some word"
        );
    }
}

#[test]
fn batch_without_matches_a_real_parse_with_an_allomorph_deleted() {
    let grammar = blocked_allomorph_snapshot();
    let words: Vec<String> = ["tta", "dda"].iter().map(|s| s.to_string()).collect();
    let id = "00000000-0000-0000-0000-0000000000e2";
    let copy = grammar_copy_without(&grammar, &[id]);
    let deleted = analysed_readings("without-blocked-copy", &copy, &words).unwrap();
    let without = without_readings("without-blocked", &grammar, &words, id).unwrap();
    assert_eq!(without, deleted);
    assert_eq!(without[0].len(), 0, "tta is lost");
    assert_eq!(without[1].len(), 1, "dda is unblocked");
}

#[test]
fn repeated_without_and_retire_flags_merge_their_ids() {
    let fixture = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "adhoc-prohibition-variant-msa-copies",
    );
    let project = fixture.dir.join("fieldworks").join("project.fwdata");
    let words = fixture_words(&fixture);
    let entries: Vec<String> = pg_fwdata::import_file_lean(&project)
        .unwrap()
        .0
        .lexicon
        .entries
        .iter()
        .map(|e| e.guid.clone())
        .collect();
    assert!(entries.len() >= 2);
    let (a, b) = (&entries[0], &entries[1]);
    let once = without_readings("merge-once", &project, &words, &format!("{a},{b}")).unwrap();
    let dir = scratch_dir("merge-twice");
    fs::write(dir.join("words.txt"), words.join("\n")).unwrap();
    let analyses = dir.join("analyses.jsonl");
    let args: Vec<String> = [
        project.to_str().unwrap(),
        dir.join("words.txt").to_str().unwrap(),
        "--out",
        dir.join("out.tsv").to_str().unwrap(),
        "--analyses",
        analyses.to_str().unwrap(),
        "--without",
        a,
        "--without",
        b,
        "--without",
        a,
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    run_batch(&args).unwrap();
    let twice: Vec<std::collections::BTreeSet<String>> = fs::read_to_string(&analyses)
        .unwrap()
        .lines()
        .map(|l| {
            let row: serde_json::Value = serde_json::from_str(l).unwrap();
            row["analyses"]
                .as_array()
                .unwrap()
                .iter()
                .map(|x| x["morphs"].to_string())
                .collect()
        })
        .collect();
    assert_eq!(twice, once);
    let both = retire_report("merge-retire-once", &project, &words, &format!("{a},{b}")).unwrap();
    let out = dir.join("retire.jsonl");
    let args: Vec<String> = [
        project.to_str().unwrap(),
        dir.join("words.txt").to_str().unwrap(),
        "--out",
        dir.join("out.tsv").to_str().unwrap(),
        "--retire",
        a,
        "--retire",
        b,
        "--retire-out",
        out.to_str().unwrap(),
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    run_batch(&args).unwrap();
    let repeated: Vec<serde_json::Value> = fs::read_to_string(out)
        .unwrap()
        .lines()
        .map(|l| serde_json::from_str(l).unwrap())
        .collect();
    assert_eq!(repeated, both);
}

#[test]
fn batch_without_refuses_unknown_unsupported_and_incompatible_requests() {
    let fixture = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "adhoc-prohibition-variant-msa-copies",
    );
    let project = fixture.dir.join("fieldworks").join("project.fwdata");
    let words = vec!["da".to_string()];
    let err = without_readings("without-unknown", &project, &words, "no-such-guid").unwrap_err();
    assert!(err.contains("--without: no-such-guid is neither"), "{err}");
    let snapshot = pg_fwdata::import_file_lean(&project).unwrap().0;
    let entry = snapshot
        .lexicon
        .entries
        .iter()
        .find(|entry| !entry.msas.is_empty())
        .expect("an entry with an MSA");
    let msa = entry.msas[0].guid().to_string();
    let err = without_readings("without-msa", &project, &words, &msa).unwrap_err();
    assert!(
        err.contains("--without") && err.contains("morphosyntactic analysis"),
        "{err}"
    );
    // One bad id among good ones still refuses the whole request.
    let mixed = format!("{},{msa}", entry.guid);
    assert!(without_readings("without-mixed", &project, &words, &mixed).is_err());
    let err = without_readings("without-xml", &fixture.grammar_path(), &words, "x").unwrap_err();
    assert!(err.contains("entry guids"), "{err}");
    let err = without_readings("without-empty", &project, &words, ",").unwrap_err();
    assert!(err.contains("at least one guid"), "{err}");
    let dir = scratch_dir("without-combos");
    fs::write(dir.join("words.txt"), "da").unwrap();
    #[cfg_attr(not(feature = "old-fst"), allow(unused_mut))]
    let mut combos = vec![
        vec!["--retire", "x", "--retire-out", "r.jsonl"],
        vec!["--stats"],
        vec!["--partials", "1"],
        vec!["--engine", "hc"],
    ];
    #[cfg(feature = "old-fst")]
    combos.push(vec!["--prefilter", "on"]);
    for extra in combos {
        let mut args = vec![
            project.to_str().unwrap().to_string(),
            dir.join("words.txt").to_str().unwrap().to_string(),
            "--out".to_string(),
            dir.join("out.tsv").to_str().unwrap().to_string(),
            "--without".to_string(),
            entry.guid.clone(),
        ];
        args.extend(extra.iter().map(|s| s.to_string()));
        let err = run_batch(&args).unwrap_err();
        assert!(
            err.contains("--without cannot be combined"),
            "{extra:?}: {err}"
        );
    }
}

#[test]
fn retire_of_entries_named_by_ad_hoc_prohibitions_drops_the_reference_and_parses() {
    let fixture = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "adhoc-prohibition-variant-msa-copies",
    );
    let project = fixture.dir.join("fieldworks").join("project.fwdata");
    let words = fixture_words(&fixture);
    let snapshot = pg_fwdata::import_file_lean(&project).unwrap().0;
    let named: std::collections::BTreeSet<String> = snapshot
        .morphology
        .adhoc_prohibitions
        .iter()
        .flat_map(|rule| match rule {
            pg_snapshot::AdhocProhibition::Allomorph {
                primary, others, ..
            }
            | pg_snapshot::AdhocProhibition::Morpheme {
                primary, others, ..
            } => std::iter::once(primary)
                .chain(others.iter())
                .cloned()
                .collect::<Vec<_>>(),
        })
        .collect();
    let owners: Vec<String> = snapshot
        .lexicon
        .entries
        .iter()
        .filter(|e| {
            e.allomorphs.iter().any(|a| named.contains(&a.guid))
                || e.msas.iter().any(|m| named.contains(m.guid()))
        })
        .map(|e| e.guid.clone())
        .collect();
    assert!(
        !owners.is_empty(),
        "the fixture names entries in prohibitions"
    );
    for owner in &owners {
        assert_retire_matches_deleted_copy("retire-adhoc", &project, &words, &[owner]);
    }
    let allomorph = snapshot
        .lexicon
        .entries
        .iter()
        .flat_map(|e| e.allomorphs.iter())
        .find(|a| named.contains(&a.guid))
        .map(|a| a.guid.clone());
    if let Some(allomorph) = allomorph {
        assert_retire_matches_deleted_copy("retire-adhoc-allo", &project, &words, &[&allomorph]);
    }
}

#[test]
fn retire_out_refuses_the_grammar_the_word_list_and_the_tsv() {
    let fixture = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "adhoc-prohibition-variant-msa-copies",
    );
    let project = fixture.dir.join("fieldworks").join("project.fwdata");
    let guid = pg_fwdata::import_file_lean(&project)
        .unwrap()
        .0
        .lexicon
        .entries[0]
        .guid
        .clone();
    let dir = scratch_dir("retire-collide");
    let grammar_copy = dir.join("grammar.fwdata");
    fs::copy(&project, &grammar_copy).unwrap();
    let words = dir.join("words.txt");
    fs::write(&words, "da\n").unwrap();
    let tsv = dir.join("out.tsv");
    let before = fs::read(&grammar_copy).unwrap();
    for (label, target) in [
        ("grammar", grammar_copy.clone()),
        ("word list", words.clone()),
        ("TSV output", tsv.clone()),
        ("grammar", dir.join("sub/../grammar.fwdata")),
    ] {
        fs::create_dir_all(dir.join("sub")).unwrap();
        let args: Vec<String> = [
            grammar_copy.to_str().unwrap(),
            words.to_str().unwrap(),
            "--out",
            tsv.to_str().unwrap(),
            "--retire",
            &guid,
            "--retire-out",
            target.to_str().unwrap(),
        ]
        .iter()
        .map(|s| s.to_string())
        .collect();
        let err = run_batch(&args).unwrap_err();
        assert!(err.contains(&format!("cannot overwrite {label}")), "{err}");
    }
    assert_eq!(fs::read(&grammar_copy).unwrap(), before);
    assert_eq!(fs::read_to_string(&words).unwrap(), "da\n");
}

#[test]
fn retire_cannot_compare_a_word_with_an_unprojectable_reading() {
    let parsed = |unprojected| crate::retire::Parsed {
        readings: Vec::new(),
        incomplete: false,
        unprojected,
    };
    let (_, lost, gained, reason) = crate::retire::compare(&parsed(0), Some(&parsed(1)));
    assert!(lost.is_empty() && gained.is_empty());
    assert!(reason.is_some_and(|r| r.contains("cannot be projected")));
    let (_, _, _, reason) = crate::retire::compare(&parsed(1), Some(&parsed(0)));
    assert!(reason.is_some());
    let (_, _, _, reason) = crate::retire::compare(&parsed(0), Some(&parsed(0)));
    assert!(reason.is_none());
}

/// The stem-msa-copies grammar with its prohibitions replaced by one that keeps `ta` away from the co-occurrence of `da` and `ba`.
fn multi_member_prohibition_snapshot(morpheme_level: bool) -> (std::path::PathBuf, String, String) {
    let fixture = pg_conformance_fixtures::require_fixture(
        "edge-cases",
        "adhoc-prohibition-variant-msa-copies",
    );
    let project = fixture.dir.join("fieldworks").join("project.fwdata");
    let mut snapshot = pg_fwdata::import_file_lean(&project).unwrap().0;
    let find = |form: &str| {
        snapshot
            .lexicon
            .entries
            .iter()
            .find(|e| e.allomorphs[0].forms.iter().any(|f| f.form == form))
            .unwrap_or_else(|| panic!("entry {form}"))
            .clone()
    };
    let (ta, da, ba) = (find("ta"), find("da"), find("ba"));
    let pick = |e: &pg_snapshot::LexEntry| {
        if morpheme_level {
            e.msas[0].guid().to_string()
        } else {
            e.allomorphs[0].guid.clone()
        }
    };
    let (primary, others) = (pick(&ta), vec![pick(&da), pick(&ba)]);
    let guid = "00000000-0000-0000-0000-0000000000a1".to_string();
    snapshot.morphology.adhoc_prohibitions = vec![if morpheme_level {
        pg_snapshot::AdhocProhibition::Morpheme {
            guid,
            disabled: false,
            primary,
            others,
            adjacency: pg_snapshot::Adjacency::Anywhere,
        }
    } else {
        pg_snapshot::AdhocProhibition::Allomorph {
            guid,
            disabled: false,
            primary,
            others,
            adjacency: pg_snapshot::Adjacency::Anywhere,
        }
    }];
    snapshot.morphology.adhoc_prohibition_groups = None;
    let path = scratch_dir("retire-multi").join(format!("multi-{morpheme_level}.json"));
    fs::write(&path, snapshot.to_json()).unwrap();
    (path, da.guid.clone(), da.allomorphs[0].guid.clone())
}

#[test]
fn retire_that_shrinks_a_surviving_prohibition_reparses_words_that_never_used_the_item() {
    let words: Vec<String> = ["taba", "tada", "ta", "da", "ba", "tadaba", "tabada"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    for morpheme_level in [false, true] {
        let (grammar, da_entry, da_allomorph) = multi_member_prohibition_snapshot(morpheme_level);
        let baseline = analysed_readings("retire-multi-base", &grammar, &words).unwrap();
        assert!(!baseline[0].is_empty(), "taba parses before the retire");
        // An allomorph retire leaves a morpheme-level prohibition's MSA reference intact.
        let ids = if morpheme_level {
            vec![da_entry]
        } else {
            vec![da_entry, da_allomorph]
        };
        for id in ids {
            let tag = format!("retire-multi-{morpheme_level}");
            let report = assert_retire_matches_deleted_copy(&tag, &grammar, &words, &[&id]);
            // The shrunk prohibition fires on ta+ba alone, so taba is lost though it never used da.
            assert_eq!(report[0]["status"], "lost", "{}", report[0]);
            assert_eq!(report[0]["reparsed"], true);
        }
    }
}

#[test]
fn retire_of_the_only_affix_in_an_obligatory_slot_reparses_the_bare_stems() {
    let fixture =
        pg_conformance_fixtures::require_fixture("edge-cases", "empty-required-template-slot");
    let project = fixture.dir.join("fieldworks").join("project.fwdata");
    let mut snapshot = pg_fwdata::import_file_lean(&project).unwrap().0;
    let slot = "469a6957-8f7a-4ecc-bbf4-434978045a96";
    let mut flipped = false;
    for pos in &mut snapshot.morphology.parts_of_speech {
        for s in pos.affix_slots.iter_mut().filter(|s| s.guid == slot) {
            s.optional = false;
            flipped = true;
        }
    }
    assert!(flipped, "the suffix slot exists");
    let grammar = scratch_dir("retire-slot").join("slot.json");
    fs::write(&grammar, snapshot.to_json()).unwrap();
    let words: Vec<String> = ["monu", "monua", "amonu"]
        .iter()
        .map(|s| s.to_string())
        .collect();
    let baseline = analysed_readings("retire-slot-base", &grammar, &words).unwrap();
    assert!(
        baseline[0].is_empty(),
        "the required slot blocks the bare stem"
    );
    assert!(!baseline[1].is_empty());
    // The retired affix was the slot's only filler, so the compiler drops the slot and the bare stem parses.
    let report = assert_retire_matches_deleted_copy(
        "retire-slot",
        &grammar,
        &words,
        &["08d86318-7f90-43bf-8629-b859e36bd67d"],
    );
    assert_eq!(report[0]["status"], "gained", "{}", report[0]);
    assert_eq!(report[0]["reparsed"], true);
}
