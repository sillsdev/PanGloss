//! What the core holds between requests, and the `ready` record it announces.

use std::sync::OnceLock;

use pg_grammar::model::Grammar;
use pg_grammar::stats_identity::StatsIdentityCatalog;
use pg_parse::{Morpher, ParseOptions};
use serde::Serialize;
use serde_json::Value;

use crate::envelope::{Limits, Op, SCHEMA, SCHEMA_VERSION};
use crate::rich_trace::TraceMetadata;

/// The engine that answers: its release and the build it came from.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct Engine {
    pub version: String,
    pub build: String,
}

/// Wall-clock milliseconds the loader spent, shown in `ready` and per answer only under `--timing`.
#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct LoadTiming {
    pub import_ms: u64,
    pub compile_ms: u64,
}

/// What the adapter learned while loading the grammar; the core never loads one itself.
#[derive(Debug, Clone)]
pub struct LoadInfo {
    pub load_ms: u64,
    /// The load's `pangloss.diagnostics` document.
    pub diagnostics: Value,
    /// `Some` turns timings on, in `ready` and in every parse answer.
    pub timing: Option<LoadTiming>,
    pub engine: Engine,
    /// What a trace-details document says about where the grammar came from.
    pub metadata: TraceMetadata,
    /// Whether the guesser is on for every parse (`--guess`), which the plain `result` text reports.
    pub guess: bool,
    /// The bounds the adapter's flags set.
    pub ceilings: Limits,
}

/// A loaded grammar with its parser and the facts about the load. Built by the adapter, borrowed by [`handle`](crate::handle).
pub struct Session<'a> {
    grammar: &'a Grammar,
    morpher: &'a Morpher<'a>,
    opts: ParseOptions,
    load: LoadInfo,
    /// Built on the first `ruleCosts` request, then kept for the life of the session.
    identities: OnceLock<StatsIdentityCatalog>,
}

impl<'a> Session<'a> {
    pub fn new(grammar: &'a Grammar, morpher: &'a Morpher<'a>, load: LoadInfo) -> Self {
        Self {
            grammar,
            morpher,
            opts: morpher.project_parse_options(),
            load,
            identities: OnceLock::new(),
        }
    }

    /// The `ready` record: the first line a server writes.
    pub fn ready(&self) -> Ready {
        Ready {
            type_: ReadyType::Ready,
            schema: SCHEMA.to_string(),
            schema_version: SCHEMA_VERSION,
            load_ms: self.load.load_ms,
            diagnostics: self.load.diagnostics.clone(),
            engine: self.load.engine.clone(),
            capabilities: Op::NAMES.iter().map(|name| (*name).to_string()).collect(),
            limits: self.load.ceilings,
            timing: self.load.timing,
        }
    }

    pub(crate) fn grammar(&self) -> &'a Grammar {
        self.grammar
    }

    pub(crate) fn morpher(&self) -> &'a Morpher<'a> {
        self.morpher
    }

    pub(crate) fn parse_options(&self) -> &ParseOptions {
        &self.opts
    }

    pub(crate) fn trace_metadata(&self) -> &TraceMetadata {
        &self.load.metadata
    }

    pub(crate) fn guess(&self) -> bool {
        self.load.guess
    }

    pub(crate) fn timing_enabled(&self) -> bool {
        self.load.timing.is_some()
    }

    pub(crate) fn identities(&self) -> &StatsIdentityCatalog {
        self.identities
            .get_or_init(|| StatsIdentityCatalog::new(self.grammar))
    }
}

#[derive(Debug, Clone, Copy, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "lowercase")]
pub enum ReadyType {
    Ready,
}

/// The first line of a session. Hosts gate on `capabilities`, and check `schema` and `schemaVersion` before anything else.
#[derive(Debug, Clone, Serialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(rename_all = "camelCase")]
pub struct Ready {
    #[serde(rename = "type")]
    pub type_: ReadyType,
    pub schema: String,
    pub schema_version: u32,
    pub load_ms: u64,
    /// The load's diagnostics, `pangloss.diagnostics`.
    pub diagnostics: Value,
    pub engine: Engine,
    /// The ops this server answers. One entry per `op` the contract defines and this adapter serves.
    pub capabilities: Vec<String>,
    /// The per-word ceilings every request runs under.
    pub limits: Limits,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timing: Option<LoadTiming>,
}
