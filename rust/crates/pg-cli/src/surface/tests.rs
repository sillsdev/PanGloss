use super::*;

/// The dispatch names `main.rs::run` matched before this table existed, pinned here.
const HISTORICAL_DISPATCH_LITERALS: &[&str] = &["batch", "generate", "parse", "import", "stats"];

#[test]
fn assessment_library_operations_are_not_cli_commands() {
    for name in ["compare", "golden-diff", "investigate"] {
        assert!(
            find_command(name).is_none(),
            "{name} remains available through pg-assess, not pangloss"
        );
    }
}

#[test]
fn table_covers_every_historical_dispatch_literal() {
    for name in HISTORICAL_DISPATCH_LITERALS {
        assert!(
            find_command(name).is_some(),
            "unexpected COMMANDS absence for {name}"
        );
    }
}

/// Extracts `Some("...")` match-arm literals from `main.rs`'s own source text.
fn some_string_match_literals(source: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut rest = source;
    while let Some(start) = rest.find("Some(\"") {
        let after = &rest[start + "Some(\"".len()..];
        let Some(end) = after.find('"') else { break };
        out.push(after[..end].to_string());
        rest = &after[end + 1..];
    }
    out
}

#[test]
fn no_dispatch_literal_in_main_escapes_the_table() {
    let source = include_str!("../main.rs");
    let known_non_command_specials = ["--version", "-V", "--describe", "--help", "-h", "describe"];
    for literal in some_string_match_literals(source) {
        if known_non_command_specials.contains(&literal.as_str()) {
            continue;
        }
        assert!(
            find_command(&literal).is_some(),
            "main.rs matches on \"{literal}\" but it has no COMMANDS row -- the table has \
                 drifted from the real dispatch"
        );
    }
}

#[test]
fn describe_json_lists_batch_with_threads_and_word_timeout_ms() {
    let spec = find_command("batch").expect("batch must be in COMMANDS");
    assert!(spec.flag("--threads").is_some());
    assert!(spec.flag("--word-timeout-ms").is_some());
    assert!(spec.flag("--analyses").is_some());
    assert!(spec.flag("--stats-manifest").is_some());
    assert!(spec.flag("--stats-profile").is_some_and(|f| f.takes_value));
    assert!(spec.flag("--work-columns").is_some_and(|f| !f.takes_value));

    let value: serde_json::Value =
        serde_json::to_value(super::describe_doc()).expect("Describe must serialize");
    let batch = value["commands"]
        .as_array()
        .expect("commands must be an array")
        .iter()
        .find(|c| c["name"] == "batch")
        .expect("batch must be listed");
    let flag_names: Vec<&str> = batch["flags"]
        .as_array()
        .expect("flags must be an array")
        .iter()
        .map(|f| f["name"].as_str().expect("flag name must be a string"))
        .collect();
    assert!(flag_names.contains(&"--threads"));
    assert!(flag_names.contains(&"--word-timeout-ms"));
    assert!(flag_names.contains(&"--analyses"));
    assert!(flag_names.contains(&"--stats-manifest"));
    assert!(flag_names.contains(&"--stats-profile"));
    assert!(flag_names.contains(&"--engine"));
}

#[test]
fn describe_json_publishes_the_facts_identity_contract() {
    let value: serde_json::Value = serde_json::to_value(super::describe_doc()).unwrap();
    assert_eq!(value["facts"]["format"], "pangloss-grammar-facts");
    assert_eq!(value["facts"]["schemaVersion"], 10);
    assert_eq!(value["facts"]["statsManifestVersion"], 3);
    assert_eq!(value["facts"]["applicationId"], 1_346_848_321);
    assert_eq!(value["facts"]["contextSchema"], "pangloss.facts-context");
    assert_eq!(value["facts"]["contextSchemaVersion"], 1);
    assert!(find_command("facts").is_some());
    assert_eq!(value["interfaces"]["serve"]["schema"], "pangloss.serve");
    assert_eq!(value["interfaces"]["serve"]["schemaVersion"], 4);
    assert_eq!(value["interfaces"]["serve"]["form"], "jsonl");
    assert_eq!(value["schema"], "pangloss.describe");
    assert_eq!(value["schemaVersion"], 2);
    assert_eq!(
        value["interfaces"]["batchTsv"]["schema"],
        "pangloss.batch-tsv"
    );
    assert_eq!(value["interfaces"]["batchTsv"]["schemaVersion"], 5);
    assert_eq!(value["interfaces"]["batchTsv"]["form"], "tsv");
    assert!(find_command("serve").is_some());
}

#[test]
fn describe_json_summaries_name_the_columns_batch_writes() {
    let spec = find_command("batch").expect("batch must be in COMMANDS");
    let work = spec
        .flag("--work-columns")
        .expect("--work-columns must be listed");
    assert!(work.summary.contains("work_steps"), "{}", work.summary);
    assert!(!work.summary.contains("steps and"), "{}", work.summary);
    let cost = spec
        .flag("--cost-column")
        .expect("--cost-column must be listed");
    assert!(cost.summary.contains("work_steps"), "{}", cost.summary);
}

#[test]
fn describe_json_work_cap_flag_documents_default_and_unbounded() {
    let spec = find_command("batch").expect("batch must be in COMMANDS");
    let flag = spec.flag("--work-cap").expect("--work-cap must be listed");
    assert!(flag.takes_value);
    assert!(flag.summary.contains("5000000000"), "{}", flag.summary);
    assert!(flag.summary.contains("unbounded"), "{}", flag.summary);
}

#[test]
fn no_subcommand_declares_the_removed_step_cap_flag() {
    for spec in COMMANDS {
        assert!(
            spec.flag("--step-cap").is_none(),
            "`{}` still declares --step-cap",
            spec.name
        );
    }
}

#[test]
fn describe_json_generate_summary_explains_request_morpheme_order() {
    let spec = find_command("generate").expect("generate must be in COMMANDS");
    assert!(spec.summary.contains("generation order, not surface order"));
}

#[test]
fn hidden_commands_are_marked_hidden_in_the_described_json() {
    let value: serde_json::Value =
        serde_json::to_value(super::describe_doc()).expect("Describe must serialize");
    for row in value["commands"].as_array().unwrap() {
        let name = row["name"].as_str().unwrap();
        let spec = find_command(name).unwrap_or_else(|| panic!("{name} must be a COMMANDS row"));
        assert_eq!(
            row["hidden"], spec.hidden,
            "{name}: hidden flag in the JSON must match its COMMANDS row"
        );
        assert!(
            !name.starts_with("__") || spec.hidden,
            "{name}: a double-underscore command is hidden"
        );
    }
}

#[test]
fn every_command_flag_starts_with_double_dash() {
    for command in COMMANDS {
        for flag in command.flags {
            assert!(
                flag.name.starts_with("--"),
                "{}: flag {:?} must be spelled with a leading --",
                command.name,
                flag.name
            );
        }
    }
}

#[test]
fn describe_json_publishes_the_why_not_capability_and_its_answered_kinds() {
    let v = serde_json::to_value(super::describe_doc()).unwrap();
    let w = &v["interfaces"]["whyNot"];
    assert_eq!(w["schema"], "pangloss.whynot");
    assert_eq!(w["ids"], "grammar-xml");
    assert_eq!(w["suiteRows"], true);
    assert_eq!(w["expectGuidChoices"], true);
    assert_eq!(
        w["kinds"],
        serde_json::json!([
            "no_morph_match",
            "environment_unmet",
            "required_slot_empty",
            "feature_clash",
            "adhoc_prohibition",
            "other_gate",
            "required_co_occurrence"
        ])
    );
}

#[test]
fn describe_json_lists_the_serve_dictionary_flag_for_hosts_that_probe_it() {
    let value: serde_json::Value =
        serde_json::to_value(super::describe_doc()).expect("Describe must serialize");
    let serve = value["commands"]
        .as_array()
        .expect("commands must be an array")
        .iter()
        .find(|c| c["name"] == "serve")
        .expect("serve must be listed");
    let flag = serve["flags"]
        .as_array()
        .expect("flags must be an array")
        .iter()
        .find(|f| f["name"] == "--dictionary")
        .expect("serve must list --dictionary");
    assert_eq!(flag["repeatable"], true, "{flag}");
    assert_eq!(flag["valueForm"], "required", "{flag}");
}

#[test]
fn describe_json_exposes_without_kinds_and_flag_output_schemas() {
    let value: serde_json::Value =
        serde_json::to_value(super::describe_doc()).expect("Describe must serialize");
    assert_eq!(
        value["interfaces"]["withoutKinds"],
        serde_json::json!(crate::without::supported_kinds())
    );
    let commands = value["commands"].as_array().expect("commands array");
    let flag_schema = |cmd: &str, flag: &str| -> Option<String> {
        commands
            .iter()
            .find(|c| c["name"] == cmd)
            .unwrap_or_else(|| panic!("missing command {cmd}"))["flags"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == flag)
            .unwrap_or_else(|| panic!("missing flag {cmd} {flag}"))
            .get("outputSchema")
            .and_then(|s| s.as_str())
            .map(str::to_string)
    };
    assert_eq!(
        flag_schema("batch", "--trace-rejections").as_deref(),
        Some("pangloss.diagnostic")
    );
    assert_eq!(
        flag_schema("parse", "--trace-details").as_deref(),
        Some("pangloss.trace-details")
    );
    assert_eq!(
        flag_schema("parse", "--json").as_deref(),
        Some("pangloss.trace")
    );
    assert_eq!(
        flag_schema("generate", "--trace-all").as_deref(),
        Some("pangloss.generate-rows")
    );
    assert_eq!(flag_schema("batch", "--threads"), None);
}
