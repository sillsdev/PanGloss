use std::collections::{BTreeMap, HashMap};

use pg_grammar::stats_identity;

use super::cache::{CacheData, RawDimension, RawWord};
use super::expected::{AllomorphSourceBridge, ExpectedDimensions, ExpectedLocator, ExpectedObject};
use super::export::{
    ExportAllomorph, ExportAllomorphSource, ExportDimension, ExportFact, ExportObject,
    ExportObjectSource, ExportWord,
};
use super::manifest::Manifest;
use super::StatsProjection;
use crate::FactsError;

pub(super) fn remap_cache(
    mut cache: CacheData,
    manifest: Manifest,
    owners: BTreeMap<(String, String), ExpectedObject>,
    dimensions: ExpectedDimensions,
    cache_sha256: String,
    cache_bytes: u64,
    manifest_sha256: String,
) -> Result<StatsProjection, FactsError> {
    // The facts schema projects grammar-object counters, not the cache's word remainder.
    let remainder_ids: Vec<i64> = cache
        .objects
        .iter()
        .filter(|o| o.kind == "unattributed")
        .map(|o| {
            if o.key != "unattributed"
                || o.label != "Unattributed"
                || o.quality != "synthetic"
                || o.morpheme_id != 0
            {
                return Err(FactsError::StatsRunUnavailable(
                    "invalid unattributed stats object".into(),
                ));
            }
            Ok(o.id)
        })
        .collect::<Result<_, _>>()?;
    for fact in cache
        .facts
        .iter()
        .filter(|f| remainder_ids.contains(&f.object_id))
    {
        if fact.stratum_id != 0
            || fact.allomorph_id != 0
            || fact.direction != "unattributed"
            || fact.attempts != 0
            || fact.work != 0
            || fact.outputs != 0
            || fact.not_applied != 0
            || fact.no_root != 0
            || fact.surface_mismatch != 0
            || fact.uses != 0
            || fact.self_time_ns != 0
        {
            return Err(FactsError::StatsRunUnavailable(
                "invalid unattributed stats fact".into(),
            ));
        }
    }
    cache.objects.retain(|o| !remainder_ids.contains(&o.id));
    cache
        .facts
        .retain(|f| !remainder_ids.contains(&f.object_id));
    // Parser work is not a grammar-object counter and this projection has no work_steps column.
    let parser_ids: Vec<i64> = cache
        .objects
        .iter()
        .filter(|o| o.kind == "parser")
        .map(|o| {
            let valid = pg_rules::stats::ParserWork::ALL.into_iter().any(|phase| {
                let identity = stats_identity::parser_identity(phase.name());
                o.key == identity.key && o.label == identity.label
            });
            if !valid || o.quality != "synthetic" || o.morpheme_id != 0 {
                return Err(FactsError::StatsRunUnavailable(
                    "invalid parser stats object".into(),
                ));
            }
            Ok(o.id)
        })
        .collect::<Result<_, _>>()?;
    for fact in cache
        .facts
        .iter()
        .filter(|f| parser_ids.contains(&f.object_id))
    {
        if fact.allomorph_id != 0
            || !matches!(fact.direction.as_str(), "analysis" | "synthesis")
            || fact.attempts != 0
            || fact.work != 0
            || fact.outputs != 0
            || fact.not_applied != 0
            || fact.no_root != 0
            || fact.surface_mismatch != 0
            || fact.uses != 0
        {
            return Err(FactsError::StatsRunUnavailable(
                "invalid parser stats fact".into(),
            ));
        }
    }
    cache.objects.retain(|o| !parser_ids.contains(&o.id));
    cache.facts.retain(|f| !parser_ids.contains(&f.object_id));
    let morphemes = remap_dimensions(cache.morphemes.clone(), &dimensions.morphemes, "morpheme")?;
    let strata = remap_dimensions(cache.strata.clone(), &dimensions.strata, "stratum")?;
    let allomorphs = remap_allomorphs(cache.allomorphs.clone(), &dimensions.allomorphs)?;
    let morpheme_id_map = raw_to_local(&cache.morphemes, &morphemes, "morpheme")?;
    let stratum_id_map = raw_to_local(&cache.strata, &strata, "stratum")?;
    let allomorph_id_map = raw_allomorph_to_local(&cache.allomorphs, &allomorphs)?;

    let mut sorted_objects = cache.objects;
    sorted_objects.sort_by(|a, b| (&a.kind, &a.key).cmp(&(&b.kind, &b.key)));
    let mut object_id_map = HashMap::new();
    let mut objects = Vec::with_capacity(sorted_objects.len());
    let mut object_sources = Vec::new();
    for (index, object) in sorted_objects.into_iter().enumerate() {
        let expected = owners
            .get(&(object.kind.clone(), object.key.clone()))
            .ok_or_else(|| {
                FactsError::StatsRunUnavailable(format!(
                    "stats object {:?} ({}) has no typed identity in the compiled Snapshot grammar",
                    object.key, object.kind
                ))
            })?;
        if object.kind != expected.kind.as_str()
            || !expected.labels.contains(&object.label)
            || object.quality != expected.quality
        {
            return Err(FactsError::StatsRunUnavailable(format!(
                "stats object {:?} identity fields do not match its typed grammar owner (kind {}, label {:?}, quality {}; expected kind {}, labels {:?}, quality {})",
                object.key,
                object.kind,
                object.label,
                object.quality,
                expected.kind.as_str(),
                expected.labels,
                expected.quality,
            )));
        }
        let morpheme_id = if let Some((key, label)) = &expected.morpheme {
            let (raw_id, _, _) = cache
                .morphemes
                .iter()
                .find(|(_, existing_key, existing_label)| {
                    existing_key.as_deref() == Some(key.as_str())
                        && existing_label.as_deref() == Some(label.as_str())
                })
                .ok_or_else(|| {
                    FactsError::StatsRunUnavailable(format!(
                        "lexical stats object {:?} has no matching morpheme dimension",
                        object.key
                    ))
                })?;
            if object.morpheme_id != *raw_id {
                return Err(FactsError::StatsRunUnavailable(format!(
                    "stats object {:?} points at a different morpheme dimension",
                    object.key
                )));
            }
            *morpheme_id_map.get(raw_id).ok_or_else(|| {
                FactsError::StatsRunUnavailable("morpheme handle did not remap".into())
            })?
        } else {
            if object.morpheme_id != 0 {
                return Err(FactsError::StatsRunUnavailable(format!(
                    "non-lexical stats object {:?} unexpectedly names a morpheme",
                    object.key
                )));
            }
            0
        };
        let local_id = i64::try_from(index + 1)
            .map_err(|_| FactsError::StatsRunUnavailable("too many stats objects".into()))?;
        object_id_map.insert(object.id, local_id);
        objects.push(ExportObject {
            id: local_id,
            key: object.key,
            kind: object.kind,
            label: expected.labels.iter().next().cloned().ok_or_else(|| {
                FactsError::StatsRunUnavailable("typed stats object has no grammar label".into())
            })?,
            identity_quality: object.quality,
            morpheme_id,
        });
        for (source_kind, source_guid, role) in &expected.sources {
            object_sources.push(ExportObjectSource {
                object_id: local_id,
                source_kind: source_kind.clone(),
                source_guid: source_guid.clone(),
                role: role.clone(),
            });
        }
    }
    object_sources.sort_by(|a, b| {
        (&a.object_id, &a.source_kind, &a.source_guid, &a.role).cmp(&(
            &b.object_id,
            &b.source_kind,
            &b.source_guid,
            &b.role,
        ))
    });

    let mut words_by_form: HashMap<String, RawWord> = cache
        .words
        .into_iter()
        .map(|word| (word.form.clone(), word))
        .collect();
    let mut word_id_map = HashMap::new();
    let mut words = Vec::with_capacity(manifest.input.word_count);
    for (index, (form, completion)) in manifest
        .input
        .words
        .iter()
        .zip(&manifest.completion.words)
        .enumerate()
    {
        let local_id = i64::try_from(index + 1)
            .map_err(|_| FactsError::StatsRunUnavailable("too many stats words".into()))?;
        if completion.status == "missing" {
            if words_by_form.contains_key(form) {
                return Err(FactsError::StatsRunUnavailable(format!(
                    "manifest calls word {form:?} missing but the cache contains its row"
                )));
            }
            words.push(ExportWord {
                id: local_id,
                form: form.clone(),
                status: "not_attempted".into(),
                elapsed_ns: None,
                passes: None,
                capped: None,
                timed_out: None,
                invalid_shape: None,
                run_id: cache.run.run_id,
            });
            continue;
        }
        let word = words_by_form.remove(form).ok_or_else(|| {
            FactsError::StatsRunUnavailable(format!(
                "manifest records word {form:?} but the frozen stats cache row is absent"
            ))
        })?;
        if word.capped != completion.capped
            || word.timed_out != completion.timed_out
            || word.invalid_shape != completion.invalid_shape
        {
            return Err(FactsError::StatsRunUnavailable(format!(
                "stats cache completion flags differ from manifest for {form:?}"
            )));
        }
        word_id_map.insert(word.id, local_id);
        words.push(ExportWord {
            id: local_id,
            form: form.clone(),
            status: completion.status.clone(),
            elapsed_ns: Some(word.elapsed_ns),
            passes: Some(word.passes),
            capped: Some(word.capped),
            timed_out: Some(word.timed_out),
            invalid_shape: Some(word.invalid_shape),
            run_id: cache.run.run_id,
        });
    }
    if let Some(form) = words_by_form.keys().next() {
        return Err(FactsError::StatsRunUnavailable(format!(
            "stats cache contains unrequested word {form:?}"
        )));
    }

    let mut facts = Vec::with_capacity(cache.facts.len());
    for fact in cache.facts {
        let get_id = |map: &HashMap<i64, i64>, name: &str, raw_id: i64| {
            map.get(&raw_id).copied().ok_or_else(|| {
                FactsError::StatsRunUnavailable(format!(
                    "stats fact refers to an unknown {name} handle {raw_id}"
                ))
            })
        };
        if !matches!(fact.direction.as_str(), "analysis" | "synthesis") {
            return Err(FactsError::StatsRunUnavailable(format!(
                "stats fact has unknown direction {:?}",
                fact.direction
            )));
        }
        facts.push(ExportFact {
            word_id: get_id(&word_id_map, "word", fact.word_id)?,
            object_id: get_id(&object_id_map, "object", fact.object_id)?,
            stratum_id: get_id(&stratum_id_map, "stratum", fact.stratum_id)?,
            allomorph_id: get_id(&allomorph_id_map, "allomorph", fact.allomorph_id)?,
            direction: fact.direction,
            attempts: fact.attempts,
            work: fact.work,
            outputs: fact.outputs,
            not_applied: fact.not_applied,
            no_root: fact.no_root,
            surface_mismatch: fact.surface_mismatch,
            uses: fact.uses,
            self_time_ns: fact.self_time_ns,
        });
    }
    facts.sort_by(|a, b| {
        (
            &a.word_id,
            &a.object_id,
            &a.stratum_id,
            &a.allomorph_id,
            &a.direction,
        )
            .cmp(&(
                &b.word_id,
                &b.object_id,
                &b.stratum_id,
                &b.allomorph_id,
                &b.direction,
            ))
    });

    let allomorph_sources = build_allomorph_sources(&allomorphs, &dimensions.allomorph_sources)?;
    Ok(StatsProjection {
        cache_sha256,
        cache_bytes,
        manifest_sha256,
        schema_version: cache.schema_version,
        counter_semantics: cache.counter_semantics,
        run: cache.run,
        morphemes,
        strata,
        allomorphs,
        objects,
        object_sources,
        allomorph_sources,
        words,
        facts,
    })
}

fn build_allomorph_sources(
    allomorphs: &[ExportAllomorph],
    expected_sources: &BTreeMap<String, Vec<AllomorphSourceBridge>>,
) -> Result<Vec<ExportAllomorphSource>, FactsError> {
    let mut rows = Vec::new();
    for allomorph in allomorphs {
        let Some(key) = allomorph.key.as_deref() else {
            continue;
        };
        let sources = expected_sources.get(key).ok_or_else(|| {
            FactsError::StatsRunUnavailable(format!(
                "allomorph {:?} has no typed compiled source map",
                key
            ))
        })?;
        if sources.is_empty() {
            continue;
        }
        for (ordinal, (guid, role, omitted)) in sources.iter().enumerate() {
            rows.push(ExportAllomorphSource {
                allomorph_id: allomorph.id,
                source_ordinal: ordinal as i64,
                source_allomorph_guid: guid.clone(),
                role: role.clone(),
                omitted: *omitted,
            });
        }
    }
    rows.sort_by(|a, b| {
        (&a.allomorph_id, &a.source_ordinal).cmp(&(&b.allomorph_id, &b.source_ordinal))
    });
    Ok(rows)
}

fn remap_dimensions(
    raw: Vec<RawDimension>,
    expected: &BTreeMap<String, ExpectedLocator>,
    name: &str,
) -> Result<Vec<ExportDimension>, FactsError> {
    validate_sentinel(&raw, name)?;
    let mut sorted = raw
        .into_iter()
        .filter(|(id, _, _)| *id != 0)
        .collect::<Vec<_>>();
    sorted.sort_by(|a, b| a.1.cmp(&b.1));
    let mut result = vec![ExportDimension {
        id: 0,
        key: None,
        label: Some(
            if name == "stratum" {
                "not applicable"
            } else {
                "NONE"
            }
            .into(),
        ),
        identity_quality: None,
    }];
    for (index, (_, key, label)) in sorted.into_iter().enumerate() {
        let key = key.ok_or_else(|| {
            FactsError::StatsRunUnavailable(format!(
                "{name} dimension has a NULL key outside its sentinel"
            ))
        })?;
        let label = label.ok_or_else(|| {
            FactsError::StatsRunUnavailable(format!("{name} dimension {key:?} has a NULL label"))
        })?;
        let identity = expected.get(&key).ok_or_else(|| {
            FactsError::StatsRunUnavailable(format!(
                "{name} dimension {key:?} has no typed identity"
            ))
        })?;
        if identity.label != label {
            return Err(FactsError::StatsRunUnavailable(format!(
                "{name} dimension {key:?} label differs from its typed identity"
            )));
        }
        result.push(ExportDimension {
            id: i64::try_from(index + 1).map_err(|_| {
                FactsError::StatsRunUnavailable(format!("too many {name} dimensions"))
            })?,
            key: Some(key),
            label: Some(label),
            identity_quality: Some(identity.quality),
        });
    }
    Ok(result)
}

fn remap_allomorphs(
    raw: Vec<RawDimension>,
    expected: &BTreeMap<String, ExpectedLocator>,
) -> Result<Vec<ExportAllomorph>, FactsError> {
    validate_sentinel(&raw, "allomorph")?;
    let mut sorted = raw
        .into_iter()
        .filter(|(id, _, _)| *id != 0)
        .collect::<Vec<_>>();
    sorted.sort_by(|a, b| a.1.cmp(&b.1));
    let mut result = vec![ExportAllomorph {
        id: 0,
        key: None,
        label: Some("NONE".into()),
        identity_quality: None,
    }];
    for (index, (_, key, label)) in sorted.into_iter().enumerate() {
        let key = key.ok_or_else(|| {
            FactsError::StatsRunUnavailable(
                "allomorph dimension has a NULL key outside its sentinel".into(),
            )
        })?;
        let label = label.ok_or_else(|| {
            FactsError::StatsRunUnavailable(format!("allomorph dimension {key:?} has a NULL label"))
        })?;
        let identity = expected.get(&key).ok_or_else(|| {
            FactsError::StatsRunUnavailable(format!(
                "allomorph dimension {key:?} has no typed identity"
            ))
        })?;
        if identity.label != label {
            return Err(FactsError::StatsRunUnavailable(format!(
                "allomorph dimension {key:?} label differs from its typed identity"
            )));
        }
        result.push(ExportAllomorph {
            id: i64::try_from(index + 1).map_err(|_| {
                FactsError::StatsRunUnavailable("too many allomorph dimensions".into())
            })?,
            key: Some(key),
            label: Some(label),
            identity_quality: Some(identity.quality),
        });
    }
    Ok(result)
}

fn raw_to_local(
    raw: &[RawDimension],
    local: &[ExportDimension],
    name: &str,
) -> Result<HashMap<i64, i64>, FactsError> {
    raw.iter()
        .map(|(raw_id, key, _)| {
            if *raw_id == 0 {
                return Ok((0, 0));
            }
            let key = key.as_deref().ok_or_else(|| {
                FactsError::StatsRunUnavailable(format!("{name} row {raw_id} has no key"))
            })?;
            let local_id = local
                .iter()
                .find(|dimension| dimension.key.as_deref() == Some(key))
                .map(|dimension| dimension.id)
                .ok_or_else(|| {
                    FactsError::StatsRunUnavailable(format!("{name} row {key:?} was not remapped"))
                })?;
            Ok((*raw_id, local_id))
        })
        .collect()
}

fn raw_allomorph_to_local(
    raw: &[RawDimension],
    local: &[ExportAllomorph],
) -> Result<HashMap<i64, i64>, FactsError> {
    raw.iter()
        .map(|(raw_id, key, _)| {
            if *raw_id == 0 {
                return Ok((0, 0));
            }
            let key = key.as_deref().ok_or_else(|| {
                FactsError::StatsRunUnavailable(format!("allomorph row {raw_id} has no key"))
            })?;
            let local_id = local
                .iter()
                .find(|dimension| dimension.key.as_deref() == Some(key))
                .map(|dimension| dimension.id)
                .ok_or_else(|| {
                    FactsError::StatsRunUnavailable(format!(
                        "allomorph row {key:?} was not remapped"
                    ))
                })?;
            Ok((*raw_id, local_id))
        })
        .collect()
}

fn validate_sentinel(raw: &[RawDimension], name: &str) -> Result<(), FactsError> {
    let sentinels: Vec<_> = raw.iter().filter(|(id, _, _)| *id == 0).collect();
    if sentinels.len() != 1 || sentinels[0].1.is_some() {
        return Err(FactsError::StatsRunUnavailable(format!(
            "{name} dimension does not contain exactly one NULL-key sentinel at handle 0"
        )));
    }
    Ok(())
}
