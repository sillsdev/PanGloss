//! Options compatibility, run metadata, word-level stats collection, and gate-key encoding.
use super::*;

/// Errors when `cache_path` already holds a different engine's runs, checked before analyzing a word or writing a row -- a report cannot span two engines.
pub(super) fn refuse_if_cache_engine_differs(
    cache: &pg_stats::StatsCache,
    new_engine: &str,
    cache_path: &std::path::Path,
) -> Result<(), String> {
    let mut stmt = cache
        .connection()
        .prepare("SELECT DISTINCT engine FROM run")
        .map_err(|e| e.to_string())?;
    let existing: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    if let Some(other) = existing.iter().find(|e| e.as_str() != new_engine) {
        return Err(format!(
            "stats: cache at {} already holds runs from engine `{other}`; a report cannot span two \
             engines -- point --cache at another path for a `{new_engine}` run",
            cache_path.display()
        ));
    }
    Ok(())
}

pub(crate) const SEARCH_BUDGET_SEMANTICS: u32 = 4;

pub(super) fn prior_options(
    conn: &rusqlite::Connection,
    cache_path: &std::path::Path,
) -> Result<Vec<serde_json::Map<String, Value>>, String> {
    let mut stmt = conn
        .prepare("SELECT options_json FROM run ORDER BY run_id")
        .map_err(|e| e.to_string())?;
    let prior: Vec<String> = stmt
        .query_map([], |row| row.get::<_, String>(0))
        .map_err(|e| e.to_string())?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| e.to_string())?;
    prior
        .into_iter()
        .map(|options_json| {
            let value = serde_json::from_str::<Value>(&options_json).map_err(|err| {
                format!(
                    "stats: cache at {} has malformed prior options JSON ({err})",
                    cache_path.display()
                )
            })?;
            value.as_object().cloned().ok_or_else(|| {
                format!(
                    "stats: cache at {} has prior options JSON that is not an object",
                    cache_path.display()
                )
            })
        })
        .collect()
}

pub(super) fn refuse_if_final_template_policy_differs(
    conn: &rusqlite::Connection,
    cache_path: &std::path::Path,
    requested: bool,
) -> Result<(), String> {
    for object in prior_options(conn, cache_path)? {
        let recorded = match object.get("always_enforce_final_templates") {
            None => false,
            Some(Value::Bool(value)) => *value,
            Some(_) => {
                return Err(format!(
                    "stats: cache at {} has non-boolean always_enforce_final_templates",
                    cache_path.display()
                ));
            }
        };
        if recorded != requested {
            return Err(format!(
                "stats: cache at {} records always_enforce_final_templates={} but requested {}; use a separate cache",
                cache_path.display(), recorded, requested
            ));
        }
    }
    Ok(())
}

pub(super) fn refuse_if_search_budget_semantics_differ(
    conn: &rusqlite::Connection,
    cache_path: &std::path::Path,
) -> Result<(), String> {
    for object in prior_options(conn, cache_path)? {
        if object
            .get("search_budget_semantics")
            .and_then(Value::as_u64)
            != Some(u64::from(SEARCH_BUDGET_SEMANTICS))
        {
            return Err(format!(
                "stats: cache at {} has older or unknown search-budget semantics; use a separate cache",
                cache_path.display()
            ));
        }
    }
    Ok(())
}

#[derive(Serialize)]
pub(super) struct StatsOptionsRecord {
    pub(super) engine: &'static str,
    pub(super) work_cap: WorkCap,
    pub(super) word_mem_cap: Option<usize>,
    pub(super) search_budget_semantics: u32,
    pub(super) word_timeout_ms: Option<u64>,
    pub(super) guess: bool,
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub(super) refuse_listed_stem_guesses: bool,
    pub(super) always_enforce_final_templates: bool,
    #[serde(flatten)]
    pub(super) word_only_search: Option<WordOnlySearchOptions>,
}

#[derive(Clone, Copy, Default, Serialize)]
pub(crate) struct WordOnlySearchOptions {
    pub(crate) capture_cap_bytes: Option<usize>,
    pub(crate) partials: u8,
}

pub(super) fn final_template_stats_line(counters: pg_rules::stats::PruneCounters) -> String {
    let mut line = String::from("FINAL_TEMPLATE_STATS_NEWLY_ANALYZED");
    for (name, value) in counters.named_fields() {
        line.push_str(&format!("\t{name}={value}"));
    }
    line
}

pub(super) fn sum_prune_rows(rows: &[pg_rules::stats::PruneRow]) -> pg_rules::stats::PruneCounters {
    let mut total = pg_rules::stats::PruneCounters::default();
    for row in rows {
        total.accumulate(&row.counters);
    }
    total
}

pub(super) fn stats_run_metadata(
    grammar_path: &str,
    grammar_hash: &str,
    options: &StatsOptionsRecord,
) -> Result<pg_stats::RunMetadata, String> {
    let identity = stats_options_identity(options)?;
    Ok(pg_stats::RunMetadata {
        build_info: crate::build_info::comparable_build().to_string(),
        fwdata_path: canonical_or_raw(grammar_path),
        grammar_hash: grammar_hash.to_string(),
        engine: options.engine.to_string(),
        options_hash: identity.hash,
        options_json: identity.json,
        created_utc: now_utc_string(),
        work_cap: Some(options.work_cap),
    })
}

pub(super) struct StatsOptionsIdentity {
    pub(super) json: String,
    pub(super) hash: String,
}

pub(super) fn stats_options_identity(
    options: &StatsOptionsRecord,
) -> Result<StatsOptionsIdentity, String> {
    let json =
        serde_json::to_string(options).map_err(|e| format!("serialize stats options: {e}"))?;
    let hash = sha256_hex(json.as_bytes());
    Ok(StatsOptionsIdentity { json, hash })
}

pub(crate) struct BatchStatsWord {
    pub(crate) record: pg_stats::WordRecord,
    pub(crate) prunes: Option<pg_rules::stats::PruneCounters>,
    /// Facts this word could not record faithfully; the run summary counts them.
    pub(crate) warnings: u64,
}

pub(crate) enum BatchStatsCollector<'g> {
    Full {
        grammar: &'g Grammar,
        identities: StatsIdentityCatalog,
    },
    WordOnly,
}

impl<'g> BatchStatsCollector<'g> {
    pub(crate) fn new(profile: StatsProfile, grammar: &'g Grammar) -> Self {
        match profile {
            StatsProfile::Full => Self::Full {
                grammar,
                identities: StatsIdentityCatalog::new(grammar),
            },
            StatsProfile::WordOnly => Self::WordOnly,
        }
    }

    pub(crate) fn parse_chunk_size(&self) -> usize {
        match self {
            // Leave room for the spool decoder to stage one word while SQLite writes the previous one.
            Self::Full { .. } => 15,
            // Word-only results have no fact vectors to buffer. Keep workers busy until the next reusable checkpoint.
            Self::WordOnly => STATS_FLUSH_BATCH,
        }
    }

    pub(crate) fn parse(
        &self,
        morpher: &pg_parse::Morpher,
        word: &str,
        opts: &pg_parse::ParseOptions,
        parse_counter: &crate::BatchParseCounter,
    ) -> Result<(pg_parse::BatchWordOutcome, BatchStatsWord), String> {
        self.parse_reports(morpher, word, opts, parse_counter)
            .map(|(result, stats, _)| (result, stats))
    }

    /// `Self::parse` plus the per-reading reports `opts` asks for (`--rules-fired`); empty when it asks for none.
    pub(crate) fn parse_reports(
        &self,
        morpher: &pg_parse::Morpher,
        word: &str,
        opts: &pg_parse::ParseOptions,
        parse_counter: &crate::BatchParseCounter,
    ) -> Result<
        (
            pg_parse::BatchWordOutcome,
            BatchStatsWord,
            pg_parse::morpher::options::ReadingReports,
        ),
        String,
    > {
        let start = std::time::Instant::now();
        parse_counter.record();
        match self {
            Self::WordOnly => {
                let (outcome, reports) = if opts.rules_fired {
                    morpher.parse_word_run(word, opts, &pg_parse::ParseRun::default())
                } else {
                    (morpher.parse_word_opts(word, opts), Default::default())
                };
                let result = pg_parse::BatchWordOutcome {
                    outcome,
                    elapsed: start.elapsed(),
                };
                let stats = BatchStatsWord {
                    record: word_record(word, &result),
                    prunes: None,
                    warnings: 0,
                };
                Ok((result, stats, reports))
            }
            Self::Full {
                grammar,
                identities,
            } => {
                let stats = morpher.stats_collector();
                let (outcome, reports) = morpher.parse_word_run(
                    word,
                    opts,
                    &pg_parse::ParseRun::default().stats(&stats),
                );
                let (rows, prunes, gates) = (stats.rows(), stats.prune_rows(), stats.gate_rows());
                let result = pg_parse::BatchWordOutcome {
                    outcome,
                    elapsed: start.elapsed(),
                };
                // One word whose facts cannot be converted must not abort the run and discard every word already measured: keep its word row, drop its facts, and count a warning.
                let stats = batch_stats_word_with_gates(
                    grammar, identities, word, &result, &rows, &prunes, &gates,
                )
                .unwrap_or_else(|error| {
                    eprintln!("warning: stats for {word:?} dropped its facts: {error}");
                    BatchStatsWord {
                        record: word_record(word, &result),
                        prunes: None,
                        warnings: 1,
                    }
                });
                Ok((result, stats, reports))
            }
        }
    }
}

pub(super) fn word_record(
    word: &str,
    outcome: &pg_parse::BatchWordOutcome,
) -> pg_stats::WordRecord {
    pg_stats::WordRecord {
        form: word.to_string(),
        elapsed_ns: outcome.elapsed.as_nanos().min(u128::from(u64::MAX)) as u64,
        work: outcome.outcome.work_steps as u64,
        passes: outcome.outcome.analyses.len() as u64,
        capped: outcome.outcome.capped,
        timed_out: outcome.outcome.timed_out,
        invalid_shape: outcome.outcome.invalid_shape,
        facts: Vec::new(),
        gates: None,
    }
}

pub(crate) fn batch_stats_word(
    grammar: &Grammar,
    identities: &StatsIdentityCatalog,
    word: &str,
    outcome: &pg_parse::BatchWordOutcome,
    rows: &[pg_rules::stats::StatsRow],
    prune_rows: &[pg_rules::stats::PruneRow],
) -> Result<BatchStatsWord, String> {
    let prunes = sum_prune_rows(prune_rows);
    let mut facts = Vec::with_capacity(rows.len() + 1);
    let mut attributed = 0u64;
    for row in rows {
        facts.push(fact_record_from_stats_row(grammar, identities, row)?);
        attributed = attributed.saturating_add(row.counters.work_steps);
    }
    let word_steps = outcome.outcome.work_steps as u64;
    // Object steps above the word total mean a counter was charged outside the word's budget: record no unattributed remainder and say so, as rich-trace does, rather than panic.
    let warnings = u64::from(attributed > word_steps);
    let unattributed = word_steps.saturating_sub(attributed);
    facts.push(pg_stats::FactRecord {
        object_key: "unattributed".into(),
        object_kind: pg_stats::ObjectKind::Unattributed,
        object_label: "Unattributed".into(),
        identity_quality: pg_stats::IdentityQuality::Synthetic,
        stratum: None,
        allomorph: None,
        morpheme: None,
        direction: pg_stats::Direction::Unattributed,
        attempts: 0,
        work: 0,
        work_steps: unattributed,
        outputs: 0,
        not_applied: 0,
        no_root: 0,
        surface_mismatch: 0,
        uses: 0,
        self_time_ns: 0,
    });
    Ok(BatchStatsWord {
        record: pg_stats::WordRecord {
            facts,
            ..word_record(word, outcome)
        },
        prunes: Some(prunes),
        warnings,
    })
}

/// Resolve compact parser identities only after the parse; the hot loop allocates no strings.
#[allow(clippy::too_many_arguments)]
pub(crate) fn batch_stats_word_with_gates(
    grammar: &Grammar,
    identities: &StatsIdentityCatalog,
    word: &str,
    outcome: &pg_parse::BatchWordOutcome,
    rows: &[pg_rules::stats::StatsRow],
    prune_rows: &[pg_rules::stats::PruneRow],
    gates: &[pg_rules::stats::GateRow],
) -> Result<BatchStatsWord, String> {
    let mut result = batch_stats_word(grammar, identities, word, outcome, rows, prune_rows)?;
    // A predicate row must belong to a grammar object; a row that does not is skipped and counted instead of panicking.
    let (owned, orphaned): (Vec<&pg_rules::stats::GateRow>, Vec<_>) =
        gates.iter().partition(|row| {
            use pg_rules::stats::ObjectKind;
            matches!(
                row.kind,
                ObjectKind::MorphRule | ObjectKind::PhonRule | ObjectKind::LexEntry
            )
        });
    result.warnings += orphaned.len() as u64;
    result.record.gates = Some(
        owned
            .into_iter()
            .map(|row| {
                use pg_rules::stats::{GateFeature, ObjectKind};
                let identity = match row.kind {
                    ObjectKind::MorphRule => identities.morph_rule(MRuleId(row.object_index)),
                    ObjectKind::PhonRule => identities.phon_rule(PRuleId(row.object_index)),
                    ObjectKind::LexEntry => identities.lex_entry(LexEntryId(row.object_index)),
                    _ => return Err("a feature predicate must have a grammar object owner".into()),
                };
                let (feature_key, feature_kind, feature_label, mode) = match row.feature {
                    GateFeature::Mpr(bit, _) | GateFeature::CompoundMpr(bit) => {
                        let feature = &grammar.mpr_features[bit as usize];
                        let mode = match row.feature {
                            GateFeature::CompoundMpr(_) => "compound-required",
                            GateFeature::Mpr(_, true) => "excluded",
                            _ => "required",
                        };
                        (
                            feature.xml_id.clone(),
                            "mpr".into(),
                            feature.name.clone(),
                            mode.into(),
                        )
                    }
                    GateFeature::StemName(index, exclude) => {
                        let name = &grammar.stem_names[index as usize];
                        (
                            name.xml_id.clone(),
                            "stem-name".into(),
                            name.name.clone().unwrap_or_default(),
                            if exclude { "excluded" } else { "required" }.into(),
                        )
                    }
                    GateFeature::Syntactic(index) => {
                        let key = syntactic_gate_key(
                            grammar,
                            grammar.fs_interner.get(pg_featstruct::FsId(index)),
                        )?;
                        (key.clone(), "syntactic".into(), key, "required".into())
                    }
                    GateFeature::InverseSyntactic(required, output) => {
                        let required = syntactic_gate_key(
                            grammar,
                            grammar.fs_interner.get(pg_featstruct::FsId(required)),
                        )?;
                        let output = syntactic_gate_key(
                            grammar,
                            grammar.fs_interner.get(pg_featstruct::FsId(output)),
                        )?;
                        let key = format!(r#"{{"output":{output},"required":{required}}}"#);
                        (
                            key.clone(),
                            "syntactic".into(),
                            key,
                            "inverse-unification".into(),
                        )
                    }
                    GateFeature::RealizationalUnification(index)
                    | GateFeature::RealizationalSubsumption(index) => {
                        let key = syntactic_gate_key(
                            grammar,
                            grammar.fs_interner.get(pg_featstruct::FsId(index)),
                        )?;
                        let mode = match row.feature {
                            GateFeature::RealizationalUnification(_) => "realizational-unification",
                            _ => "realizational-subsumption",
                        };
                        (key.clone(), "syntactic".into(), key, mode.into())
                    }
                    GateFeature::Pos(bits) => {
                        let mut builder = pg_featstruct::FeatureStructBuilder::new();
                        builder.add(
                            grammar.syn_features.pos,
                            pg_featstruct::FeatureValue::Symbolic(pg_featstruct::SymbolBits(bits)),
                        );
                        let key = syntactic_gate_key(grammar, &builder.build())?;
                        (key.clone(), "pos".into(), key, "required".into())
                    }
                };
                Ok(pg_stats::GateRecord {
                    object_key: identity.key.clone(),
                    object_kind: to_stats_kind(identity.kind),
                    object_label: identity.label.clone(),
                    identity_quality: to_stats_quality(identity.quality),
                    morpheme: stats_owner_morpheme(grammar, row.kind, row.object_index),
                    feature_key,
                    feature_kind,
                    feature_label,
                    mode,
                    passed: row.passed,
                    blocked: row.blocked,
                })
            })
            .collect::<Result<_, String>>()?,
    );
    Ok(result)
}

/// Canonical nested feature/value IDs; values in one predicate are a collective FS comparison.
pub(super) fn syntactic_gate_key(
    grammar: &Grammar,
    fs: &pg_featstruct::FeatureStruct,
) -> Result<String, String> {
    let mut values = BTreeMap::new();
    for (id, value) in fs.entries() {
        let def = &grammar.syn_features.features[id.0 as usize];
        let value = match value {
            pg_featstruct::FeatureValue::Symbolic(bits) => {
                let pg_grammar::model::SynFeatureKind::Symbolic { symbols, .. } = &def.kind else {
                    return Err("symbolic gate has no symbol dictionary".into());
                };
                let mut ids: Vec<_> = symbols
                    .iter()
                    .enumerate()
                    .filter(|(i, _)| bits.0 & (1u64 << i) != 0)
                    .map(|(_, (id, _))| id)
                    .collect();
                ids.sort();
                serde_json::json!(ids)
            }
            pg_featstruct::FeatureValue::Complex(nested) => {
                serde_json::from_str(&syntactic_gate_key(grammar, nested)?)
                    .map_err(|e| e.to_string())?
            }
        };
        values.insert(def.xml_id.clone(), value);
    }
    serde_json::to_string(&values).map_err(|e| e.to_string())
}
