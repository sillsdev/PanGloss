//! The `pangloss --describe` document: the types it serializes and the function that builds it from the command table.

use serde::Serialize;

use super::*;

/// The top-level identity and command document printed by `pangloss --describe`.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct Describe {
    pub(super) schema: &'static str,
    pub(super) schema_version: u32,
    pub(super) binary: &'static str,
    pub(super) facts: FactsDescribe,
    pub(super) interfaces: InterfacesDescribe,
    pub(super) commands: Vec<CommandOut>,
    /// Environment variables the binary reads; experimental developer knobs and cache roots.
    pub(super) environment: &'static [crate::surface_detail::EnvVar],
}

/// A flag row as `--describe` prints it: the declared name, value flag and summary, then the additive keys of `surface_detail`.
#[derive(Serialize)]
pub(super) struct FlagOut {
    #[serde(flatten)]
    pub(super) spec: FlagSpec,
    #[serde(flatten)]
    pub(super) detail: FlagDetailOut,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FlagDetailOut {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) value_type: Option<&'static str>,
    #[serde(rename = "enum", skip_serializing_if = "<[_]>::is_empty")]
    pub(super) values: &'static [&'static str],
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) default: Option<&'static str>,
    pub(super) value_form: ValueForm,
    pub(super) repeatable: bool,
    pub(super) level: Level,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) output_schema: Option<&'static str>,
}

#[derive(Serialize)]
pub(super) struct ExitCodeOut {
    pub(super) code: u8,
    pub(super) meaning: &'static str,
}

/// A command row as `--describe` prints it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct CommandOut {
    pub(super) name: &'static str,
    pub(super) summary: &'static str,
    pub(super) hidden: bool,
    pub(super) positionals: &'static [&'static str],
    pub(super) flags: Vec<FlagOut>,
    pub(super) level: Level,
    pub(super) output_schema: &'static [crate::formats::Format],
    pub(super) exit_codes: Vec<ExitCodeOut>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub(super) error_codes: Vec<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub(super) example: Option<&'static str>,
}

pub(super) fn command_out(spec: &'static CommandSpec) -> CommandOut {
    let level = command_level(spec.name).unwrap_or_else(|| {
        panic!(
            "surface_detail::command_level has no row for `{}`",
            spec.name
        )
    });
    let detail = command_detail(spec.name);
    CommandOut {
        name: spec.name,
        summary: spec.summary,
        hidden: spec.hidden,
        positionals: spec.positionals,
        flags: spec
            .flags
            .iter()
            .map(|flag| {
                let d = flag_detail(spec.name, flag.name).unwrap_or_else(|| {
                    panic!(
                        "surface_detail has no entry for `{} {}`",
                        spec.name, flag.name
                    )
                });
                FlagOut {
                    spec: *flag,
                    detail: FlagDetailOut {
                        value_type: d.value_type,
                        values: d.values,
                        default: d.default,
                        value_form: if flag.takes_value {
                            d.value_form
                        } else {
                            ValueForm::None
                        },
                        repeatable: d.repeatable,
                        level: d.level.unwrap_or(level),
                        output_schema: d.output_schema,
                    },
                }
            })
            .collect(),
        level,
        output_schema: detail.output_schema,
        exit_codes: detail
            .exit_codes
            .iter()
            .map(|(code, meaning)| ExitCodeOut {
                code: *code,
                meaning,
            })
            .collect(),
        error_codes: detail
            .error_codes
            .iter()
            .chain(detail.engine_error_codes)
            .copied()
            .collect(),
        example: detail.example,
    }
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct FactsDescribe {
    pub(super) format: &'static str,
    pub(super) schema_version: u32,
    pub(super) application_id: i64,
    pub(super) context_schema: &'static str,
    pub(super) context_schema_version: u32,
    pub(super) stats_manifest_version: u32,
}

/// The `--describe` document version; additive capabilities such as `interfaces.batchTsv` do not change it.
pub(crate) const DESCRIBE_SCHEMA_VERSION: u32 = 2;

/// Wire-protocol versions this binary speaks, so a host can gate on them before launching a mode.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct InterfacesDescribe {
    /// The serve stream's declared format; its `ready` line carries the same `schema` and `schemaVersion`.
    pub(super) serve: crate::formats::Format,
    pub(super) batch_tsv: crate::formats::Format,
    pub(super) diagnostic: serde_json::Value,
    pub(super) why_not: WhyNotDescribe,
    /// Object kinds accepted by `--without`, derived directly from the `--without` parser.
    pub(super) without_kinds: Vec<&'static str>,
    pub(super) serve_ops: serde_json::Value,
    /// The error document a failing `--json` command prints on stdout, and the codes every command shares.
    pub(super) error: serde_json::Value,
}

/// The why-not capability. A binary without the `whyNot` key (or without the `why-not` command row) cannot answer why-not and a host must refuse; `ids` says every id in a report is a `grammar.xml` id or a typed absence, which is a promise earlier why-not builds did not make.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub(super) struct WhyNotDescribe {
    pub(super) schema: &'static str,
    pub(super) ids: &'static str,
    pub(super) suite_rows: bool,
    /// `--expect-json` accepts a choice that carries only a `guid`, so a host can refuse on a build that needs a morpheme id.
    pub(super) expect_guid_choices: bool,
    /// The failure kinds answered today; any other kind is `unknown`.
    pub(super) kinds: Vec<String>,
}

pub(super) fn interfaces() -> InterfacesDescribe {
    InterfacesDescribe {
        serve: crate::formats::SERVE,
        batch_tsv: crate::formats::BATCH_TSV,
        diagnostic: crate::diagnostic::describe(),
        why_not: WhyNotDescribe {
            schema: pg_parse::why_not::SCHEMA,
            ids: "grammar-xml",
            suite_rows: true,
            expect_guid_choices: true,
            kinds: pg_parse::why_not::FailureKind::answered(),
        },
        without_kinds: crate::without::supported_kinds(),
        serve_ops: {
            #[cfg_attr(not(feature = "foma-tools"), allow(unused_mut))]
            let mut ops = serde_json::json!({
                "parse": pg_service::ops::parse::describe(),
                "generate": pg_service::ops::generate::describe(),
                "effects": pg_service::ops::effects::describe(),
                "inventory": pg_service::ops::inventory::describe(),
                "match": pg_service::ops::match_::describe(),
                "segment": pg_service::ops::segment::describe(),
            "check": pg_service::ops::check::describe(),
                "classify": pg_service::ops::classify::describe(),
                "suggest": pg_service::ops::suggest::describe(),
                "templates": pg_service::ops::templates::describe(),
                "stems": pg_service::ops::stems::describe(),
                "lexicon": pg_service::ops::lexicon::describe(),
                "lexiconSearch": pg_service::ops::lexicon_search::describe(),
                "wordLists": pg_service::ops::word_lists::describe(),
                "textPolicy": pg_service::ops::text_policy::describe(),
                "morphemeStats": pg_service::ops::morpheme_stats::describe(),
                "documentStats": pg_service::ops::document_stats::describe(),
                "keyboardCostTable": pg_service::ops::keyboard::describe(),
            });
            #[cfg(feature = "foma-tools")]
            {
                ops["screen"] = pg_service::ops::screen::describe();
            }
            ops
        },
        error: serde_json::json!({
            "schema": "pangloss.error",
            "schemaVersion": crate::cli_error::SCHEMA_VERSION,
            "sharedCodes": crate::cli_error::SHARED_CODES,
            "outOfMemoryExit": pg_cost::oom::OUT_OF_MEMORY_EXIT,
            "outOfMemoryCode": "run.out-of-memory",
        }),
    }
}

pub(super) fn describe_doc() -> Describe {
    Describe {
        schema: crate::formats::DESCRIBE.schema,
        schema_version: DESCRIBE_SCHEMA_VERSION,
        binary: "pangloss",
        facts: FactsDescribe {
            format: pg_facts::FACT_FORMAT,
            schema_version: pg_facts::FACT_SCHEMA_VERSION,
            application_id: pg_facts::APPLICATION_ID,
            context_schema: pg_facts::FACTS_CONTEXT_SCHEMA,
            context_schema_version: pg_facts::FACTS_CONTEXT_SCHEMA_VERSION,
            stats_manifest_version: pg_facts::STATS_MANIFEST_FORMAT_VERSION,
        },
        interfaces: interfaces(),
        commands: COMMANDS.iter().map(command_out).collect(),
        environment: ENVIRONMENT,
    }
}
