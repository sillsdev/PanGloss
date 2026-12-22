//! `pangloss --describe` and `docs/formats/INTERFACES.md` must agree: every command, flag, serve op and output schema id is in both, and every flag, command and env var declares what a host needs to gate on it.

use std::collections::BTreeSet;
use std::path::Path;
use std::process::Command;

use serde_json::Value;

const BIN: &str = env!("CARGO_BIN_EXE_pangloss");
const LEVELS: &[&str] = &["experimental", "stable", "frozen"];
const VALUE_FORMS: &[&str] = &["required", "optional", "none"];

/// Positionals that name an output and are not yet an `--out` flag. Any other positional named `out*` fails the gate.
const OUTPUT_POSITIONALS_UNTIL_540: &[(&str, &str)] = &[];

/// Documented flags a default build does not compile.
const FEATURE_GATED_FLAGS: &[&str] = &[
    "--word-phase-marks",
    "--summary-out",
    "--morphemes",
    "--query",
    "--deadline-ms",
    "--template-stage",
    "--cache-dir",
    "--screen-first",
];

fn describe() -> Value {
    let out = Command::new(BIN)
        .arg("--describe")
        .output()
        .expect("run pangloss --describe");
    assert!(out.status.success(), "--describe failed");
    serde_json::from_slice(&out.stdout).expect("--describe is JSON")
}

fn read(path: &str) -> String {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..");
    std::fs::read_to_string(root.join(path)).unwrap_or_else(|e| panic!("read {path}: {e}"))
}

fn commands(doc: &Value) -> &Vec<Value> {
    doc["commands"].as_array().expect("commands array")
}

#[test]
fn every_command_and_flag_declares_a_level() {
    let doc = describe();
    let mut missing = Vec::new();
    for c in commands(&doc) {
        let name = c["name"].as_str().unwrap();
        if !c["level"].as_str().is_some_and(|l| LEVELS.contains(&l)) {
            missing.push(format!("command {name}"));
        }
        for f in c["flags"].as_array().unwrap() {
            let flag = f["name"].as_str().unwrap();
            if !f["level"].as_str().is_some_and(|l| LEVELS.contains(&l)) {
                missing.push(format!("{name} {flag}: level"));
            }
            if !f["valueForm"]
                .as_str()
                .is_some_and(|v| VALUE_FORMS.contains(&v))
            {
                missing.push(format!("{name} {flag}: valueForm"));
            }
            let takes = f["takes_value"].as_bool().unwrap();
            if takes && f["valueType"].as_str().is_none() {
                missing.push(format!("{name} {flag}: valueType"));
            }
            if !takes && f["valueForm"] != "none" {
                missing.push(format!("{name} {flag}: bare flag with a value form"));
            }
            if f["valueType"] == "enum" && f["enum"].as_array().is_none_or(|v| v.is_empty()) {
                missing.push(format!("{name} {flag}: enum without values"));
            }
            if f["valueType"] != "enum" && f.get("enum").is_some() {
                missing.push(format!("{name} {flag}: enum values on a non-enum"));
            }
            if flag.starts_with("--trace-")
                && !f["outputSchema"].as_str().is_some_and(|s| !s.is_empty())
            {
                missing.push(format!("{name} {flag}: --trace-* flag lacks outputSchema"));
            }
            if let Some(schema) = f.get("outputSchema") {
                let Some(id) = schema.as_str().filter(|s| !s.is_empty()) else {
                    missing.push(format!(
                        "{name} {flag}: outputSchema must be a non-empty string"
                    ));
                    continue;
                };
                let declared_on_cmd = c["outputSchema"]
                    .as_array()
                    .is_some_and(|arr| arr.iter().any(|entry| entry["schema"] == id));
                if !declared_on_cmd {
                    missing.push(format!(
                        "{name} {flag}: flag outputSchema `{id}` is not in command outputSchema"
                    ));
                }
            }
        }
        if c["exitCodes"].as_array().is_none_or(|v| v.is_empty()) {
            missing.push(format!("command {name}: exitCodes"));
        }
        let declares_usage_exit = c["exitCodes"]
            .as_array()
            .is_some_and(|v| v.iter().any(|e| e["code"] == 2));
        if !declares_usage_exit {
            missing.push(format!("command {name}: exit code 2 (usage error)"));
        }
    }
    assert!(
        missing.is_empty(),
        "undeclared --describe detail:\n{}",
        missing.join("\n")
    );
}

#[test]
fn every_env_var_is_declared_with_a_level_and_a_summary() {
    let doc = describe();
    let env = doc["environment"].as_array().expect("environment list");
    assert!(!env.is_empty());
    let mut seen = BTreeSet::new();
    for v in env {
        let name = v["name"].as_str().unwrap();
        assert!(seen.insert(name), "{name} declared twice");
        assert!(
            LEVELS.contains(&v["level"].as_str().unwrap()),
            "{name}: level"
        );
        assert!(
            !v["summary"].as_str().unwrap().is_empty(),
            "{name}: summary"
        );
    }
}

/// The backticked tokens of a table cell, each cut at its first space, `[` or `=` so that `--trace[=file]` and `--engine hc/fst` name the flag.
fn backticked(cell: &str) -> Vec<String> {
    cell.split('`')
        .skip(1)
        .step_by(2)
        .map(|t| {
            let t = t.split_whitespace().next().unwrap_or("");
            t.split(['[', '=']).next().unwrap_or("").to_string()
        })
        .collect()
}

/// The level a table's level cell gives each token it names: a leading base level, then `` `--a`, `--b` frozen `` style overrides.
fn cell_levels(cell: &str, tokens: &[String]) -> Vec<(String, String)> {
    let mut words = cell.split(|c: char| c.is_whitespace() || c == ';' || c == '(' || c == ')');
    let first = words.next().unwrap_or("").trim_matches(',').to_string();
    assert!(
        LEVELS.contains(&first.as_str()),
        "level cell `{cell}` must start with a level"
    );
    let mut out: Vec<(String, String)> =
        tokens.iter().map(|t| (t.clone(), first.clone())).collect();
    let mut pending: Vec<String> = Vec::new();
    for w in cell
        .split(|c: char| c.is_whitespace() || c == ';' || c == '(' || c == ')')
        .skip(1)
    {
        let w = w.trim_matches(',');
        if w.starts_with("`--") {
            pending.push(
                w.trim_matches('`')
                    .split(['[', '='])
                    .next()
                    .unwrap()
                    .to_string(),
            );
        } else if LEVELS.contains(&w) {
            for p in pending.drain(..) {
                for entry in out.iter_mut().filter(|(t, _)| *t == p) {
                    entry.1 = w.to_string();
                }
            }
        } else if !w.is_empty() {
            pending.clear();
        }
    }
    out
}

fn table_rows<'a>(doc: &'a str, heading: &str) -> Vec<Vec<&'a str>> {
    let start = doc
        .find(heading)
        .unwrap_or_else(|| panic!("INTERFACES.md has no `{heading}`"));
    doc[start + heading.len()..]
        .lines()
        .skip(1)
        .skip_while(|l| !l.starts_with('|'))
        .take_while(|l| l.starts_with('|'))
        .skip(2)
        .map(|l| {
            l.trim()
                .trim_matches('|')
                .split('|')
                .map(str::trim)
                .collect()
        })
        .collect()
}

#[test]
fn flag_group_rows_match_describe_exactly_and_in_level() {
    let doc = describe();
    let inventory = read("docs/formats/INTERFACES.md");
    let mut problems = BTreeSet::new();
    let mut described: BTreeSet<String> = BTreeSet::new();
    let mut levels: Vec<(String, String)> = Vec::new();
    for c in commands(&doc) {
        for f in c["flags"].as_array().unwrap() {
            let name = f["name"].as_str().unwrap().to_string();
            described.insert(name.clone());
            levels.push((name, f["level"].as_str().unwrap().to_string()));
        }
    }
    let mut documented = BTreeSet::new();
    for row in table_rows(&inventory, "### Flag groups worth knowing") {
        let flags: Vec<String> = backticked(row[1])
            .into_iter()
            .filter(|t| t.starts_with("--"))
            .collect();
        for (flag, level) in cell_levels(row.last().unwrap(), &flags) {
            documented.insert(flag.clone());
            if !described.contains(&flag) {
                continue;
            }
            if !levels.iter().any(|(n, l)| *n == flag && *l == level) {
                problems.insert(format!("{flag}: INTERFACES.md says {level}, --describe says otherwise on every command"));
            }
        }
    }
    for flag in &described {
        if !documented.contains(flag) {
            problems.insert(format!(
                "{flag}: in --describe, in no flag-group row of INTERFACES.md"
            ));
        }
    }
    assert!(
        problems.is_empty(),
        "flag rows disagree:\n{}",
        problems.into_iter().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn documented_flags_exist_in_describe_unless_the_build_lacks_the_command() {
    let doc = describe();
    let inventory = read("docs/formats/INTERFACES.md");
    let described: BTreeSet<&str> = commands(&doc)
        .iter()
        .flat_map(|c| c["flags"].as_array().unwrap())
        .map(|f| f["name"].as_str().unwrap())
        .collect();
    let mut gone = BTreeSet::new();
    for row in table_rows(&inventory, "### Flag groups worth knowing") {
        for t in backticked(row[1])
            .into_iter()
            .filter(|t| t.starts_with("--"))
        {
            // Rows for foma-tools commands name flags a default build does not carry.
            if !described.contains(t.as_str())
                && !row[0].contains("dev tooling")
                && !FEATURE_GATED_FLAGS.contains(&t.as_str())
            {
                gone.insert(t);
            }
        }
    }
    assert!(
        gone.is_empty(),
        "INTERFACES.md names flags --describe lacks: {gone:?}"
    );
}

#[test]
fn command_table_levels_match_describe() {
    let doc = describe();
    let inventory = read("docs/formats/INTERFACES.md");
    let mut problems = Vec::new();
    for row in table_rows(&inventory, "## CLI commands") {
        let names: Vec<String> = backticked(row[0])
            .into_iter()
            .filter(|t| !t.starts_with('-'))
            .collect();
        for (name, level) in cell_levels(row.last().unwrap(), &names) {
            if let Some(c) = commands(&doc).iter().find(|c| c["name"] == name.as_str()) {
                if c["level"] != level.as_str() {
                    problems.push(format!(
                        "{name}: INTERFACES.md {level}, --describe {}",
                        c["level"]
                    ));
                }
            }
        }
    }
    assert!(problems.is_empty(), "{}", problems.join("\n"));
}

#[test]
fn inventory_names_every_command_serve_op_and_schema_id() {
    let doc = describe();
    let inventory = read("docs/formats/INTERFACES.md");
    let mut missing = BTreeSet::new();
    for c in commands(&doc) {
        let name = c["name"].as_str().unwrap();
        if !inventory.contains(&format!("`{name}`")) {
            missing.insert(format!("command {name}"));
        }
        for format in c["outputSchema"].as_array().unwrap() {
            let id = format["schema"].as_str().unwrap();
            if !inventory.contains(id) {
                missing.insert(format!("schema id {id} (of {name})"));
            }
        }
    }
    for op in doc["interfaces"]["serveOps"].as_object().unwrap().keys() {
        if !inventory.contains(&format!("`{op}`")) {
            missing.insert(format!("serve op {op}"));
        }
    }
    for id in [
        doc["interfaces"]["whyNot"]["schema"].as_str().unwrap(),
        "pangloss.diagnostic",
    ] {
        if !inventory.contains(id) {
            missing.insert(format!("schema id {id}"));
        }
    }
    assert!(
        doc["interfaces"]["withoutKinds"]
            .as_array()
            .is_some_and(|kinds| !kinds.is_empty()
                && kinds
                    .iter()
                    .all(|k| k.as_str().is_some_and(|s| !s.is_empty()))),
        "interfaces.withoutKinds must list the accepted --without object kinds"
    );
    assert!(
        missing.is_empty(),
        "docs/formats/INTERFACES.md is missing:\n{}",
        missing.into_iter().collect::<Vec<_>>().join("\n")
    );
}

#[test]
fn output_schema_ids_are_documented_under_docs_formats() {
    let doc = describe();
    let mut corpus = String::new();
    for entry in
        std::fs::read_dir(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../docs/formats"))
            .unwrap()
    {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|x| x == "md") {
            corpus.push_str(&std::fs::read_to_string(path).unwrap());
        }
    }
    for c in commands(&doc) {
        for format in c["outputSchema"].as_array().unwrap() {
            let id = format["schema"].as_str().unwrap();
            assert!(
                corpus.contains(id),
                "{id} (output of {}) is in no docs/formats file",
                c["name"]
            );
        }
    }
}

#[test]
fn a_positional_named_as_an_output_is_a_listed_debt() {
    let doc = describe();
    let mut found = BTreeSet::new();
    for c in commands(&doc) {
        let name = c["name"].as_str().unwrap();
        for p in c["positionals"].as_array().unwrap() {
            let p = p.as_str().unwrap();
            if p.starts_with("out") {
                found.insert((name.to_string(), p.to_string()));
            }
        }
    }
    let listed: BTreeSet<(String, String)> = OUTPUT_POSITIONALS_UNTIL_540
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
    let new: Vec<_> = found.difference(&listed).collect();
    assert!(
        new.is_empty(),
        "new output positional (use an `--out`-style flag, #540): {new:?}"
    );
    let present: BTreeSet<&str> = commands(&doc)
        .iter()
        .map(|c| c["name"].as_str().unwrap())
        .collect();
    let stale: Vec<_> = listed
        .difference(&found)
        .filter(|(command, _)| present.contains(command.as_str()))
        .collect();
    assert!(
        stale.is_empty(),
        "OUTPUT_POSITIONALS_UNTIL_540 lists a positional that is gone: {stale:?}"
    );
}

/// The flag names a `--help` text lists: every line of its "Flags:" section that starts with two spaces and a dash.
fn help_flags(text: &str) -> BTreeSet<String> {
    let mut in_flags = false;
    let mut flags = BTreeSet::new();
    for line in text.lines() {
        if line == "Flags:" {
            in_flags = true;
        } else if !line.starts_with("  ") {
            in_flags = false;
        } else if in_flags {
            if let Some(rest) = line.strip_prefix("  -") {
                let token = rest.split_whitespace().next().unwrap_or_default();
                let name = token.split('[').next().unwrap_or(token);
                flags.insert(format!("-{name}"));
            }
        }
    }
    flags
}

#[test]
fn every_command_help_exits_zero_on_stdout_and_lists_exactly_the_described_flags() {
    let doc = describe();
    for c in commands(&doc) {
        let name = c["name"].as_str().unwrap();
        for switch in ["--help", "-h"] {
            let out = Command::new(BIN)
                .args([name, switch])
                .output()
                .unwrap_or_else(|e| panic!("run pangloss {name} {switch}: {e}"));
            assert!(
                out.status.success(),
                "{name} {switch}: exit {:?}",
                out.status
            );
            assert!(out.stderr.is_empty(), "{name} {switch}: wrote to stderr");
            let text = String::from_utf8(out.stdout).expect("help is UTF-8");
            assert!(
                text.starts_with(&format!("usage: pangloss {name}")),
                "{name} {switch}: {text}"
            );
            let described: BTreeSet<String> = c["flags"]
                .as_array()
                .unwrap()
                .iter()
                .map(|f| f["name"].as_str().unwrap().to_string())
                .collect();
            assert_eq!(help_flags(&text), described, "{name} {switch}");
            if let Some(example) = c.get("example").and_then(Value::as_str) {
                assert!(text.contains(example), "{name}: example missing from help");
            }
        }
    }
}

#[test]
fn top_level_help_lists_every_visible_command_on_stdout_with_exit_zero() {
    let doc = describe();
    for switch in ["--help", "-h"] {
        let out = Command::new(BIN).arg(switch).output().unwrap();
        assert!(out.status.success(), "{switch}: exit {:?}", out.status);
        assert!(out.stderr.is_empty(), "{switch}: wrote to stderr");
        let text = String::from_utf8(out.stdout).unwrap();
        for c in commands(&doc).iter().filter(|c| c["hidden"] == false) {
            let name = c["name"].as_str().unwrap();
            assert!(
                text.lines().any(|l| l.starts_with(&format!("  {name}  "))),
                "{switch}: missing command {name}"
            );
        }
    }
}

#[test]
fn trace_flags_appear_in_the_help_of_the_commands_that_take_them() {
    for name in ["batch", "parse"] {
        let out = Command::new(BIN).args([name, "--help"]).output().unwrap();
        let text = String::from_utf8(out.stdout).unwrap();
        assert!(text.contains("--trace-rejections"), "{name}");
    }
}

#[test]
fn inventory_documents_the_exit_table_and_the_shared_error_codes() {
    let inventory = read("docs/formats/INTERFACES.md");
    let errors = read("docs/formats/error.md");
    assert!(
        inventory.contains("error.md"),
        "INTERFACES.md links the exit-code table"
    );
    let doc = describe();
    for code in 0..=3 {
        assert!(
            errors.contains(&format!("| {code} |")),
            "error.md lacks the row for exit code {code}"
        );
    }
    for code in doc["interfaces"]["error"]["sharedCodes"]
        .as_array()
        .unwrap()
    {
        let code = code.as_str().unwrap();
        assert!(
            errors.contains(&format!("| `{code}` |")),
            "error.md lacks the shared error code {code}"
        );
    }
    for c in doc["commands"].as_array().unwrap() {
        for e in c["exitCodes"].as_array().unwrap() {
            let code = e["code"].as_u64().unwrap();
            assert!(
                code <= 3,
                "{}: exit code {code} is not in the table",
                c["name"]
            );
        }
    }
}

fn kat_snapshot() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../../docs/divergences/evidence/071/kat-snapshot.json")
}

fn run_json(args: &[&std::ffi::OsStr]) -> Value {
    let out = Command::new(BIN).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "{args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    serde_json::from_slice(&out.stdout).unwrap_or_else(|e| panic!("{args:?} is not JSON: {e}"))
}

fn run_json_file(args: &[&std::ffi::OsStr], file: &Path) -> Value {
    let out = Command::new(BIN).args(args).output().unwrap();
    assert!(out.status.success(), "{args:?}");
    serde_json::from_slice(&std::fs::read(file).unwrap()).unwrap()
}

fn assert_envelope(what: &str, doc: &Value) {
    let schema = doc["schema"]
        .as_str()
        .unwrap_or_else(|| panic!("{what} carries no `schema`: {doc}"));
    assert!(schema.starts_with("pangloss."), "{what}: {schema}");
    assert!(
        doc["schemaVersion"].as_u64().is_some_and(|v| v >= 1),
        "{what} carries no integer `schemaVersion`: {doc}"
    );
}

#[test]
fn every_json_document_carries_schema_and_schema_version() {
    let kat = kat_snapshot();
    let kat = kat.as_os_str();
    let os = |s: &'static str| std::ffi::OsStr::new(s);
    let dir = crate::scratch_support::root().join(format!("pg-envelope-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let facts = dir.join("facts.sqlite");
    let context = dir.join("context.json");
    std::fs::write(
        &context,
        r#"{"schema":"pangloss.facts-context","schemaVersion":1,"baselineToken":{"id":"envelope"},"inputKind":"baseline","dryRunDigest":null}"#,
    )
    .unwrap();
    let expect = dir.join("expect.json");
    std::fs::write(
        &expect,
        r#"[[[{"guid":{"entry_guid":"00000000-0000-0000-0000-000000000030","msa_guid":"00000000-0000-0000-0000-000000000032"}}]]]"#,
    )
    .unwrap();
    let docs = [
        ("--describe", run_json(&[os("--describe")])),
        ("parse --trace --json", {
            let trace = dir.join("trace.json");
            let arg = std::ffi::OsString::from(format!("--trace={}", trace.display()));
            run_json_file(
                &[os("parse"), kat, os("kad"), arg.as_os_str(), os("--json")],
                &trace,
            )
        }),
        (
            "parse --trace-details",
            run_json(&[
                os("parse"),
                kat,
                os("kad"),
                os("--trace"),
                os("--json"),
                os("--trace-details"),
            ]),
        ),
        (
            "why-not --json",
            run_json(&[
                os("why-not"),
                kat,
                os("kad"),
                os("--expect-json"),
                expect.as_os_str(),
                os("--json"),
            ]),
        ),
        ("grammar-health", run_json(&[os("grammar-health"), kat])),
        (
            "facts --json",
            run_json(&[
                os("facts"),
                kat,
                os("--out"),
                facts.as_os_str(),
                os("--context"),
                context.as_os_str(),
                os("--json"),
            ]),
        ),
        (
            "export-hc-xml --json",
            run_json(&[
                os("export-hc-xml"),
                kat,
                os("--out"),
                dir.join("kat.xml").as_os_str(),
                os("--json"),
            ]),
        ),
    ];
    let mut docs = Vec::from(docs);
    let words = dir.join("words.txt");
    std::fs::write(&words, "kad\nkat\n").unwrap();
    let analyses = dir.join("analyses.jsonl");
    let out = Command::new(BIN)
        .args([
            os("batch"),
            kat,
            words.as_os_str(),
            os("--out"),
            dir.join("batch.tsv").as_os_str(),
            os("--analyses"),
            analyses.as_os_str(),
        ])
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let first_row = std::fs::read_to_string(&analyses).unwrap();
    docs.push((
        "batch --analyses row",
        serde_json::from_str(first_row.lines().next().unwrap()).unwrap(),
    ));
    let request = dir.join("request.json");
    std::fs::write(
        &request,
        r#"{"schemaVersion":2,"limits":{"workCap":5000000,"timeoutMs":10000},"examples":[{"id":"e1","context":{"kind":"fwdataEntry","entryGuid":"00000000-0000-0000-0000-000000000030","msaGuid":"00000000-0000-0000-0000-000000000032","msaClass":"MoStemMsa"},"underlying":"kat","expected":["kad"]}]}"#,
    )
    .unwrap();
    docs.push((
        "phonology-examples",
        run_json(&[os("phonology-examples"), kat, request.as_os_str()]),
    ));
    let described = describe();
    for (what, doc) in &docs {
        assert_envelope(what, doc);
        let command = what.split_whitespace().next().unwrap();
        if command == "--describe" {
            continue;
        }
        let row = commands(&described)
            .iter()
            .find(|c| c["name"] == command)
            .unwrap_or_else(|| panic!("{what}: no command {command} in --describe"));
        let declared =
            row["outputSchema"].as_array().unwrap().iter().any(|f| {
                f["schema"] == doc["schema"] && f["schemaVersion"] == doc["schemaVersion"]
            });
        assert!(
            declared,
            "{what} writes {} {} but the outputSchema of {command} is {}",
            doc["schema"], doc["schemaVersion"], row["outputSchema"]
        );
    }
    let error = Command::new(BIN)
        .args(["parse", "--json", "--no-such-flag"])
        .output()
        .unwrap();
    assert_eq!(error.status.code(), Some(2));
    assert_envelope(
        "error document",
        &serde_json::from_slice(&error.stdout).unwrap(),
    );
    let _ = std::fs::remove_dir_all(&dir);
}

#[test]
fn every_output_schema_row_names_a_schema_and_version_and_streams_say_their_form() {
    let doc = describe();
    assert_envelope("--describe", &doc);
    let mut forms = BTreeSet::new();
    for c in commands(&doc) {
        for format in c["outputSchema"].as_array().unwrap() {
            assert!(
                format["schema"]
                    .as_str()
                    .is_some_and(|s| s.starts_with("pangloss")),
                "{}: {format}",
                c["name"]
            );
            assert!(format["schemaVersion"].as_u64().is_some(), "{format}");
            forms.insert(format["form"].as_str().unwrap().to_string());
        }
    }
    for form in ["json", "jsonl", "tsv", "sqlite"] {
        assert!(forms.contains(form), "no command declares a {form} output");
    }
    let serve = commands(&doc)
        .iter()
        .find(|c| c["name"] == "serve")
        .unwrap();
    assert_eq!(serve["outputSchema"][0]["form"], "jsonl");
    assert_eq!(doc["interfaces"]["serve"]["form"], "jsonl");
}
