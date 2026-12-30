//! `constrain`: read-only morphosyntactic and template legality oracle for constrained decoding (`#1545`).
//! Wire shape: `docs/formats/serve-protocol.md`.

mod batch;
mod emit;
mod lookahead;
mod state_hash;
mod surface;
mod types;
mod walker;

use pg_grammar::model::{Grammar, MRuleId};
use pg_lexicon::{identity_class_id, SignatureId, ValidationState};
use pg_parse::source_identity::{resolve_fw_entry_msa, stem_msas_of_entry, SourceIdentityError};
use pg_snapshot::FwClass;

use crate::bounds::Bounds;
use crate::envelope::{AnswerBody, ErrorBody, ErrorCode};
use crate::ops::ServiceOp;
use crate::session::Session;
use crate::StopReason;

pub use batch::{ConstrainBatchAnswer, ConstrainBatchRequest, MAX_CONSTRAIN_BATCH_REQUESTS};
use emit::{build_morpheme_entries, build_slot_entries};
use lookahead::{
    pending_suffix_derivations_for_prefixes, prefix_can_reach_root,
    prune_pending_template_transitions, prune_transitions_by_reachability,
};
use state_hash::{hash_prefix_states, hash_walk_states, hash_walk_states_with_pending};
use surface::{collect_surface_prefix_step, compatible_stem_classes_for_prefixes, PrefixState};
pub use types::{
    describe, CompoundNonHeadSide, ConstrainAnswer, ConstrainMorphemeEntry, ConstrainMorphemeKind,
    ConstrainMorphemeRef, ConstrainOrder, ConstrainRequest, ConstrainRootRef, ConstrainSlotEntry,
};
use types::{ERROR_CODES, REQUEST_FIELDS};
pub(crate) use walker::ConstrainGrammarCache;
use walker::{
    collect_next_for_states, current_pos, run_sequence,
    run_surface_prefix_before_template_suffix_with_cap, GrammarIndex, WalkState,
};

impl ServiceOp for ConstrainRequest {
    const NAME: &'static str = "constrain";
    const PANIC_MESSAGE: &'static str = "constrain panicked; see stderr";
    const REQUEST_FIELDS: &'static [&'static str] = REQUEST_FIELDS;
    const ERROR_CODES: &'static [&'static str] = ERROR_CODES;

    fn describe() -> Option<serde_json::Value> {
        Some(describe())
    }

    fn dispatch(
        self,
        session: &Session,
        bounds: &Bounds,
    ) -> Result<(usize, AnswerBody), ErrorBody> {
        let slot = session.resolve_grammar(self.language.as_deref(), self.grammar_id.as_deref())?;
        run_slot(session, slot, &self, bounds).map(|body| (slot, AnswerBody::Constrain(body)))
    }
}

pub(super) fn bad_request(reason: &'static str, msg: impl Into<String>) -> ErrorBody {
    ErrorBody::new(ErrorCode::BadRequest, msg).with_field("reason", reason)
}

fn resolve_morpheme_ref(
    idx: &GrammarIndex<'_>,
    step_index: usize,
    mref: &ConstrainMorphemeRef,
) -> Result<MRuleId, ErrorBody> {
    let g = idx.grammar;
    let rule_id = mref
        .rule_id
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let entry_guid = mref
        .entry_guid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());
    let msa_guid = mref
        .msa_guid
        .as_deref()
        .map(str::trim)
        .filter(|s| !s.is_empty());

    if let Some(key) = rule_id {
        let Some(&mrid) = idx.cache.key_to_rule.get(key) else {
            return Err(bad_request(
                "unknown_morpheme",
                format!("morphemes[{step_index}]: unknown ruleId {key:?}"),
            ));
        };
        if entry_guid.is_some() || msa_guid.is_some() {
            let Some(morpheme) = g.mrules.get(mrid.0 as usize).and_then(|d| d.morpheme()) else {
                return Err(bad_request(
                    "invalid_sequence",
                    format!(
                        "morphemes[{step_index}]: compounding rule {key:?} has no entryGuid/msaGuid"
                    ),
                ));
            };
            let info = &g.morphemes[morpheme.0 as usize];
            if let Some(eg) = entry_guid {
                let actual = info.owner.as_ref().map(|o| o.entry_guid.as_str());
                if actual != Some(eg) {
                    return Err(bad_request(
                        "invalid_sequence",
                        format!(
                            "morphemes[{step_index}]: entryGuid {eg:?} does not match ruleId {key:?}"
                        ),
                    ));
                }
            }
            if let Some(mg) = msa_guid {
                let rep = g.representative_msa(mg);
                if info.source_msa_guid.as_deref() != Some(rep) {
                    return Err(bad_request(
                        "invalid_sequence",
                        format!(
                            "morphemes[{step_index}]: msaGuid {mg:?} does not match ruleId {key:?}"
                        ),
                    ));
                }
            }
        }
        return Ok(mrid);
    }

    let Some(eg) = entry_guid else {
        return Err(bad_request(
            "invalid_sequence",
            format!("morphemes[{step_index}]: provide ruleId or entryGuid"),
        ));
    };
    let matches: Vec<MRuleId> = g
        .mrules
        .iter()
        .enumerate()
        .filter_map(|(i, def)| {
            let m = def.morpheme()?;
            let info = g.morphemes.get(m.0 as usize)?;
            if info.owner.as_ref().map(|o| o.entry_guid.as_str()) != Some(eg) {
                return None;
            }
            if let Some(mg) = msa_guid {
                let rep = g.representative_msa(mg);
                if info.source_msa_guid.as_deref() != Some(rep) {
                    return None;
                }
            }
            Some(MRuleId(i as u32))
        })
        .collect();
    match matches.as_slice() {
        [] => Err(bad_request(
            "unknown_morpheme",
            format!("morphemes[{step_index}]: no affix rule matches entryGuid {eg:?}"),
        )),
        [one] => Ok(*one),
        _ => Err(bad_request(
            "invalid_sequence",
            format!(
                "morphemes[{step_index}]: entryGuid {eg:?} matches multiple rules; specify ruleId"
            ),
        )),
    }
}

type SeedStates = (Vec<WalkState>, Option<String>);

fn resolve_seed_states(
    session: &Session,
    slot_idx: usize,
    request: &ConstrainRequest,
) -> Result<Option<SeedStates>, ErrorBody> {
    let g = session.grammar_of(slot_idx);
    if request.root.is_some() && request.stem_class.is_some() {
        return Err(bad_request(
            "conflicting_selector",
            "send at most one of \"root\" and \"stemClass\", not both",
        ));
    }
    if request.bound_root && request.root.is_some() {
        return Err(bad_request(
            "conflicting_selector",
            "\"boundRoot\" cannot be combined with \"root\"",
        ));
    }
    if request.bound_root && request.stem_class.is_none() {
        return Err(bad_request(
            "conflicting_selector",
            "\"boundRoot\" requires \"stemClass\"",
        ));
    }

    if let Some(root) = &request.root {
        let has_entry = root.entry_guid.is_some();
        let has_msa = root.msa_guid.is_some();
        let has_supplied = root.supplied_entry.is_some();
        if has_supplied && (has_entry || has_msa) {
            return Err(bad_request(
                "conflicting_selector",
                "\"suppliedEntry\" cannot be combined with \"entryGuid\" or \"msaGuid\"",
            ));
        }
        if let Some(supplied_id) = root.supplied_entry.as_deref() {
            let id = supplied_id.trim();
            if id.is_empty() {
                return Err(bad_request(
                    "unknown_supplied_root",
                    "\"suppliedEntry\" must not be empty",
                ));
            }
            return resolve_supplied_root(session, slot_idx, id).map(Some);
        }
        let Some(raw_entry) = root.entry_guid.as_deref() else {
            return Err(bad_request(
                "missing_selector",
                "\"root\" requires either \"entryGuid\" or \"suppliedEntry\"",
            ));
        };
        let entry_guid = raw_entry.trim();
        if entry_guid.is_empty() {
            return Err(bad_request(
                "unknown_entry",
                "\"entryGuid\" must not be empty",
            ));
        }
        return resolve_official_root(g, entry_guid, root.msa_guid.as_deref()).map(Some);
    }

    if let Some(raw_class) = request.stem_class.as_deref() {
        let sig_str = raw_class.trim();
        if sig_str.is_empty() {
            return Err(bad_request(
                "unknown_stem_class",
                "\"stemClass\" must not be empty",
            ));
        }
        let sig_id = SignatureId::parse(sig_str).map_err(|_| {
            bad_request(
                "unknown_stem_class",
                format!("unknown stemClass {sig_str:?}"),
            )
        })?;
        return resolve_stem_class(session, slot_idx, &sig_id, request.bound_root).map(Some);
    }

    if request.order == ConstrainOrder::Firing {
        return Err(bad_request(
            "missing_selector",
            "\"root\" or \"stemClass\" is required when order is \"firing\"",
        ));
    }

    Ok(None)
}

fn resolve_official_root(
    g: &Grammar,
    entry_guid: &str,
    msa_guid: Option<&str>,
) -> Result<SeedStates, ErrorBody> {
    let resolved_msa = match msa_guid {
        Some(raw) => {
            let trimmed = raw.trim();
            if trimmed.is_empty() {
                return Err(bad_request("unknown_msa", "\"msaGuid\" must not be empty"));
            }
            trimmed.to_string()
        }
        None => {
            let msas = stem_msas_of_entry(g, entry_guid).map_err(|err| match err {
                SourceIdentityError::UnknownEntry
                | SourceIdentityError::EmptyLexicon
                | SourceIdentityError::AuthoredIdentityUnavailable => {
                    bad_request("unknown_entry", format!("unknown entryGuid {entry_guid:?}"))
                }
                other => bad_request("unknown_entry", format!("{entry_guid:?}: {other:?}")),
            })?;
            match msas.as_slice() {
                [] => {
                    return Err(bad_request(
                        "unknown_msa",
                        format!("entryGuid {entry_guid:?} has no stem MSA"),
                    ));
                }
                [one] => one.clone(),
                _ => {
                    return Err(bad_request(
                        "unknown_msa",
                        format!(
                            "entryGuid {entry_guid:?} has multiple stem MSAs; specify \"msaGuid\""
                        ),
                    ));
                }
            }
        }
    };

    let entry_id =
        resolve_fw_entry_msa(g, entry_guid, &resolved_msa, FwClass::MoStemMsa).map_err(|err| {
            match err {
                SourceIdentityError::UnknownEntry
                | SourceIdentityError::EmptyLexicon
                | SourceIdentityError::AuthoredIdentityUnavailable => {
                    bad_request("unknown_entry", format!("unknown entryGuid {entry_guid:?}"))
                }
                SourceIdentityError::UnknownMsa
                | SourceIdentityError::MsaNotOwnedByEntry
                | SourceIdentityError::UnsupportedMsaClass => bad_request(
                    "unknown_msa",
                    format!("unknown msaGuid {resolved_msa:?} for entry {entry_guid:?}"),
                ),
                SourceIdentityError::AmbiguousIdentity => bad_request(
                    "invalid_sequence",
                    format!("ambiguous entry/msa identity {entry_guid:?}/{resolved_msa:?}"),
                ),
            }
        })?;

    let entry = &g.entries[entry_id.0 as usize];
    let stratum = g
        .morphemes
        .get(entry.morpheme.0 as usize)
        .map_or(0, |m| m.stratum.0 as usize);
    let syn_fs = g.fs_interner.get(entry.syn_fs).clone();
    let root_partial = entry.is_partial();
    let stem_class = identity_class_id(g, entry).map(|s| s.as_str().to_string());

    let mut states = Vec::new();
    if entry.allomorphs.is_empty() {
        states.push(
            WalkState::from_root(stratum, syn_fs, entry.mpr.clone(), None, root_partial)
                .with_root_morpheme(entry.morpheme),
        );
    } else {
        for allo in &entry.allomorphs {
            states.push(
                WalkState::from_root(
                    stratum,
                    syn_fs.clone(),
                    entry.mpr.clone(),
                    allo.stem_name,
                    root_partial,
                )
                .with_root_morpheme(entry.morpheme)
                .with_root_bound(allo.is_bound),
            );
        }
    }
    Ok((states, stem_class))
}

fn resolve_supplied_root(
    session: &Session,
    slot_idx: usize,
    supplied_id: &str,
) -> Result<SeedStates, ErrorBody> {
    let g = session.grammar_of(slot_idx);
    let lexicon = session.lexicon_of(slot_idx).map_err(|_| {
        bad_request(
            "unknown_supplied_root",
            format!("no active supplied lexicon for root {supplied_id:?}"),
        )
    })?;
    let snapshot = lexicon.snapshot();
    let entry = snapshot
        .entries()
        .iter()
        .find(|e| e.id.as_str() == supplied_id && matches!(e.state, ValidationState::Active))
        .ok_or_else(|| {
            bad_request(
                "unknown_supplied_root",
                format!("unknown or inactive supplied root {supplied_id:?}"),
            )
        })?;
    let catalog = lexicon.catalog();
    let mut states = Vec::new();
    let mut first_sig = None;
    for sig_id in &entry.signatures {
        if let Some(resolved) = catalog.resolved(sig_id) {
            if first_sig.is_none() {
                first_sig = Some(sig_id.as_str().to_string());
            }
            states.push(WalkState::from_root(
                resolved.stratum.0 as usize,
                g.fs_interner.get(resolved.syn_fs).clone(),
                resolved.mpr.clone(),
                None,
                false,
            ));
        }
    }
    if states.is_empty() {
        return Err(bad_request(
            "unknown_supplied_root",
            format!("supplied root {supplied_id:?} has no active stem class in this grammar"),
        ));
    }
    Ok((states, first_sig))
}

fn resolve_stem_class(
    session: &Session,
    slot_idx: usize,
    sig_id: &SignatureId,
    bound_root: bool,
) -> Result<SeedStates, ErrorBody> {
    let g = session.grammar_of(slot_idx);
    let mut resolved_owned = if let Ok(lexicon) = session.lexicon_of(slot_idx) {
        lexicon.catalog().resolved(sig_id).cloned()
    } else {
        None
    };
    if resolved_owned.is_none() {
        let catalog = session.grammars[slot_idx]
            .parsable_class_catalog()
            .map_err(|e| ErrorBody::new(ErrorCode::Internal, e))?;
        resolved_owned = catalog.resolved(sig_id).cloned();
    }
    let Some(resolved) = resolved_owned else {
        return Err(bad_request(
            "unknown_stem_class",
            format!("unknown stemClass {:?}", sig_id.as_str()),
        ));
    };
    let state = WalkState::from_root(
        resolved.stratum.0 as usize,
        g.fs_interner.get(resolved.syn_fs).clone(),
        resolved.mpr,
        None,
        false,
    )
    .with_root_bound(bound_root);
    Ok((vec![state], Some(sig_id.as_str().to_string())))
}

fn invalid_answer(stem_class: Option<String>) -> ConstrainAnswer {
    ConstrainAnswer {
        phonology_checked: false,
        valid: false,
        can_end: false,
        can_take_root: None,
        compatible_stem_classes: None,
        state_hash: None,
        current_pos: None,
        stem_class,
        next_slots: Vec::new(),
        next_morphemes: Vec::new(),
        complete: true,
        stop_reason: None,
    }
}

fn stopped_answer(stem_class: Option<String>, reason: StopReason) -> ConstrainAnswer {
    ConstrainAnswer {
        phonology_checked: false,
        valid: true,
        can_end: false,
        can_take_root: None,
        compatible_stem_classes: None,
        state_hash: None,
        current_pos: None,
        stem_class,
        next_slots: Vec::new(),
        next_morphemes: Vec::new(),
        complete: false,
        stop_reason: Some(reason),
    }
}

/// Answers one `constrain` request using the slot's cached grammar index.
pub(crate) fn run_slot(
    session: &Session,
    slot_idx: usize,
    request: &ConstrainRequest,
    bounds: &Bounds,
) -> Result<ConstrainAnswer, ErrorBody> {
    let cache = session.grammars[slot_idx].constrain_cache();
    run_slot_with_cache(session, slot_idx, cache, request, bounds)
}

/// Answers one `constrain` request against an explicit grammar cache.
pub(crate) fn run_slot_with_cache(
    session: &Session,
    slot_idx: usize,
    cache: &ConstrainGrammarCache,
    request: &ConstrainRequest,
    bounds: &Bounds,
) -> Result<ConstrainAnswer, ErrorBody> {
    let mut work = 0usize;
    run_slot_with_work(session, slot_idx, cache, request, bounds, &mut work)
}

/// Answers one `constrain` request against an explicit grammar cache using a caller-owned work counter.
pub(crate) fn run_slot_with_work(
    session: &Session,
    slot_idx: usize,
    cache: &ConstrainGrammarCache,
    request: &ConstrainRequest,
    bounds: &Bounds,
    work: &mut usize,
) -> Result<ConstrainAnswer, ErrorBody> {
    let g = session.grammar_of(slot_idx);
    let seed = resolve_seed_states(session, slot_idx, request)?;
    let idx = GrammarIndex::new(g, cache);

    let mut rule_ids = Vec::with_capacity(request.morphemes.len());
    for (i, mref) in request.morphemes.iter().enumerate() {
        rule_ids.push(resolve_morpheme_ref(&idx, i, mref)?);
    }

    // Surface mode without a root/stemClass: walk legal prefix chains outermost-to-innermost.
    let Some((initial_states, stem_class)) = seed else {
        let mut p_states = vec![PrefixState::initial()];
        for &mrid in &rule_ids {
            *work += 1;
            if let Some(reason) = bounds.stop_now(*work) {
                return Ok(stopped_answer(None, reason));
            }
            if !idx.rule_is_prefix(mrid) {
                return Ok(invalid_answer(None));
            }
            let step = collect_surface_prefix_step(
                &idx,
                &p_states,
                request.include_derivation,
                Some(mrid),
            );
            if step.next_states.is_empty() {
                return Ok(invalid_answer(None));
            }
            p_states = step.next_states;
        }
        let step = collect_surface_prefix_step(&idx, &p_states, request.include_derivation, None);
        let (slots, rules) = if request.prune_dead_ends {
            let mut live_rules: std::collections::HashSet<u32> = std::collections::HashSet::new();
            let mut seen: std::collections::HashSet<u32> = std::collections::HashSet::new();
            for &(mrid, _) in &step.rules {
                if !seen.insert(mrid.0) {
                    continue;
                }
                let next = collect_surface_prefix_step(
                    &idx,
                    &p_states,
                    request.include_derivation,
                    Some(mrid),
                );
                let live = match prefix_can_reach_root(
                    &idx,
                    &next.next_states,
                    request.include_derivation,
                    bounds,
                    work,
                ) {
                    Ok(ok) => ok,
                    Err(reason) => return Ok(stopped_answer(None, reason)),
                };
                if live {
                    live_rules.insert(mrid.0);
                }
            }
            let kept_rules: Vec<_> = step
                .rules
                .into_iter()
                .filter(|(mrid, _)| live_rules.contains(&mrid.0))
                .collect();
            let live_slots: std::collections::HashSet<_> = kept_rules
                .iter()
                .filter_map(|(_, sp)| sp.as_ref().map(|p| (p.template_idx, p.slot_idx)))
                .collect();
            let kept_slots: Vec<_> = step
                .slots
                .into_iter()
                .filter(|sr| live_slots.contains(sr))
                .collect();
            (kept_slots, kept_rules)
        } else {
            (step.slots, step.rules)
        };
        let (compatible_stem_classes, compat_capped) = if step.can_take_root {
            let prefixes_rev: Vec<MRuleId> = rule_ids.iter().rev().copied().collect();
            let catalog = session.grammars[slot_idx]
                .parsable_class_catalog()
                .map_err(|e| ErrorBody::new(ErrorCode::Internal, e))?;
            match compatible_stem_classes_for_prefixes(
                &idx,
                catalog,
                &prefixes_rev,
                request.include_derivation,
                request.include_compounding,
                bounds,
                work,
            )? {
                Ok(res) => (Some(res.classes), res.capped),
                Err(reason) => return Ok(stopped_answer(None, reason)),
            }
        } else {
            (None, false)
        };
        return Ok(ConstrainAnswer {
            phonology_checked: false,
            valid: true,
            can_end: false,
            can_take_root: Some(step.can_take_root),
            compatible_stem_classes,
            state_hash: (!compat_capped).then(|| hash_prefix_states(&p_states)),
            current_pos: None,
            stem_class: None,
            next_slots: build_slot_entries(g, &slots),
            next_morphemes: build_morpheme_entries(&idx, &rules, request.compact)?,
            complete: !compat_capped,
            stop_reason: compat_capped.then_some(StopReason::WorkLimit),
        });
    };

    let mut pending_template_states: Vec<WalkState> = Vec::new();
    let mut pending_deriv_rules = Vec::new();
    let mut pending_base_states: Vec<WalkState> = Vec::new();
    let mut pending_prefixes_rev: Option<Vec<MRuleId>> = None;
    let mut pending_capped = false;
    let (states_result, surface_post_root_only) = match request.order {
        ConstrainOrder::Firing => (
            run_sequence(
                &idx,
                &initial_states,
                &rule_ids,
                request.include_derivation,
                request.include_compounding,
                bounds,
                work,
            ),
            false,
        ),
        ConstrainOrder::Surface => {
            let lead_prefixes = rule_ids
                .iter()
                .take_while(|&&mrid| idx.rule_is_prefix(mrid))
                .count();
            let trailing = &rule_ids[lead_prefixes..];
            // Once a non-prefix appears in surface order, no prefix may follow it.
            if trailing.iter().any(|&mrid| idx.rule_is_prefix(mrid)) {
                return Ok(invalid_answer(stem_class));
            }
            let prefixes_rev: Vec<MRuleId> =
                rule_ids[..lead_prefixes].iter().rev().copied().collect();
            let has_suffix = !trailing.is_empty();
            // Compiled template slots are `[suffix_slots..., prefix_slots.rev()...]`; try suffixes-then-prefixes first, falling back to prefixes-then-suffixes.
            let mut primary = Vec::with_capacity(rule_ids.len());
            primary.extend_from_slice(trailing);
            primary.extend_from_slice(&prefixes_rev);
            let res = run_sequence(
                &idx,
                &initial_states,
                &primary,
                request.include_derivation,
                request.include_compounding,
                bounds,
                work,
            );
            let mut final_res = match res {
                Ok(None) if has_suffix && !prefixes_rev.is_empty() => {
                    let mut alt = Vec::with_capacity(rule_ids.len());
                    alt.extend_from_slice(&prefixes_rev);
                    alt.extend_from_slice(trailing);
                    run_sequence(
                        &idx,
                        &initial_states,
                        &alt,
                        request.include_derivation,
                        request.include_compounding,
                        bounds,
                        work,
                    )
                }
                other => other,
            };
            // Keep pre-prefix template suffix states and pending derivational chains alive behind outer prefixes (both before and after trailing suffixes).
            if !prefixes_rev.is_empty() && final_res.is_ok() {
                let pending_base_res = if has_suffix {
                    run_sequence(
                        &idx,
                        &initial_states,
                        trailing,
                        request.include_derivation,
                        request.include_compounding,
                        bounds,
                        work,
                    )
                } else {
                    Ok(Some(initial_states.clone()))
                };
                match pending_base_res {
                    Err(reason) => final_res = Err(reason),
                    Ok(None) => {}
                    Ok(Some(base_states)) => {
                        match run_surface_prefix_before_template_suffix_with_cap(
                            &idx,
                            &base_states,
                            &prefixes_rev,
                            request.include_derivation,
                            request.include_compounding,
                            bounds,
                            work,
                        ) {
                            Ok(pending_tpl) => {
                                pending_capped |= pending_tpl.capped;
                                pending_template_states = pending_tpl.states;
                            }
                            Err(reason) => final_res = Err(reason),
                        }
                        if final_res.is_ok() && request.include_derivation {
                            match pending_suffix_derivations_for_prefixes(
                                &idx,
                                &base_states,
                                &prefixes_rev,
                                request.include_derivation,
                                request.include_compounding,
                                request.prune_dead_ends,
                                bounds,
                                work,
                            ) {
                                Ok(pending) => {
                                    pending_capped |= pending.capped;
                                    pending_deriv_rules = pending.rules;
                                }
                                Err(reason) => final_res = Err(reason),
                            }
                        }
                        if !pending_template_states.is_empty() || !pending_deriv_rules.is_empty() {
                            pending_base_states = base_states;
                            pending_prefixes_rev = Some(prefixes_rev);
                        }
                    }
                }
            }
            (final_res, has_suffix)
        }
    };

    let states = match states_result {
        Ok(Some(next)) => next,
        Ok(None) => {
            if let Some(pending_pfx) = pending_prefixes_rev.as_deref() {
                let (p_slots, mut p_rules) = if pending_template_states.is_empty() {
                    (Vec::new(), Vec::new())
                } else if request.prune_dead_ends {
                    match prune_pending_template_transitions(
                        &idx,
                        &pending_template_states,
                        pending_pfx,
                        request.include_derivation,
                        request.include_compounding,
                        bounds,
                        work,
                    ) {
                        Ok(out) => out,
                        Err(reason) => return Ok(stopped_answer(stem_class, reason)),
                    }
                } else {
                    let next = collect_next_for_states(
                        &idx,
                        &pending_template_states,
                        request.include_derivation,
                        request.include_compounding,
                        true,
                    );
                    (next.slots, next.rules)
                };
                p_rules.extend(pending_deriv_rules);
                let hash_states = if pending_template_states.is_empty() {
                    &pending_base_states
                } else {
                    &pending_template_states
                };
                return Ok(ConstrainAnswer {
                    phonology_checked: false,
                    valid: true,
                    can_end: false,
                    can_take_root: None,
                    compatible_stem_classes: None,
                    state_hash: (!pending_capped)
                        .then(|| hash_walk_states_with_pending(hash_states, pending_pfx, false)),
                    current_pos: current_pos(g, hash_states)?,
                    stem_class,
                    next_slots: build_slot_entries(g, &p_slots),
                    next_morphemes: build_morpheme_entries(&idx, &p_rules, request.compact)?,
                    complete: !pending_capped,
                    stop_reason: pending_capped.then_some(StopReason::WorkLimit),
                });
            }
            if pending_capped {
                return Ok(stopped_answer(stem_class, StopReason::WorkLimit));
            }
            return Ok(invalid_answer(stem_class));
        }
        Err(reason) => return Ok(stopped_answer(stem_class, reason)),
    };

    let (mut slots, mut rules, can_end) = if request.prune_dead_ends {
        match prune_transitions_by_reachability(
            &idx,
            &states,
            request.include_derivation,
            request.include_compounding,
            surface_post_root_only,
            bounds,
            work,
        ) {
            Ok(out) => out,
            Err(reason) => return Ok(stopped_answer(stem_class, reason)),
        }
    } else {
        let next = collect_next_for_states(
            &idx,
            &states,
            request.include_derivation,
            request.include_compounding,
            surface_post_root_only,
        );
        (next.slots, next.rules, next.can_end)
    };
    if let Some(pending_pfx) = pending_prefixes_rev.as_deref() {
        if !pending_template_states.is_empty() {
            let (p_slots, p_rules) = if request.prune_dead_ends {
                match prune_pending_template_transitions(
                    &idx,
                    &pending_template_states,
                    pending_pfx,
                    request.include_derivation,
                    request.include_compounding,
                    bounds,
                    work,
                ) {
                    Ok(out) => out,
                    Err(reason) => return Ok(stopped_answer(stem_class, reason)),
                }
            } else {
                let next = collect_next_for_states(
                    &idx,
                    &pending_template_states,
                    request.include_derivation,
                    request.include_compounding,
                    true,
                );
                (next.slots, next.rules)
            };
            slots.extend(p_slots);
            rules.extend(p_rules);
        }
        rules.extend(pending_deriv_rules);
    }
    let state_hash = if pending_capped {
        None
    } else if let Some(pending_pfx) = pending_prefixes_rev.as_deref() {
        Some(hash_walk_states_with_pending(&states, pending_pfx, true))
    } else {
        Some(hash_walk_states(&states))
    };
    Ok(ConstrainAnswer {
        phonology_checked: false,
        valid: true,
        can_end,
        can_take_root: None,
        compatible_stem_classes: None,
        state_hash,
        current_pos: current_pos(g, &states)?,
        stem_class,
        next_slots: build_slot_entries(g, &slots),
        next_morphemes: build_morpheme_entries(&idx, &rules, request.compact)?,
        complete: !pending_capped,
        stop_reason: pending_capped.then_some(StopReason::WorkLimit),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bounds::CancelToken;
    use pg_grammar::model::MorphemeOwner;

    fn load_kat_grammar() -> Grammar {
        const FWDATA: &str = include_str!(
            "../../../../../../docs/divergences/evidence/071/kat-fixture-with-k.fwdata"
        );
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("kat.fwdata");
        std::fs::write(&path, FWDATA).unwrap();
        let loaded = pg_load::load(
            pg_load::Source::Path(&path),
            &pg_load::LoadOptions::default(),
        )
        .expect("kat fixture loads");
        std::sync::Arc::try_unwrap(loaded.grammar)
            .unwrap_or_else(|_| panic!("loaded grammar should have a unique Arc"))
    }

    #[test]
    fn cached_constrain_index_matches_uncached_and_preserves_first_sense_tiebreak() {
        let mut grammar = load_kat_grammar();
        let affix_info = grammar
            .morphemes
            .iter()
            .find(|m| m.owner.is_some() && m.source_msa_guid.is_some())
            .expect("affix morpheme with owner and msa")
            .clone();
        let entry = affix_info.owner.as_ref().unwrap().entry_guid.clone();
        let msa = affix_info.source_msa_guid.as_ref().unwrap().clone();
        let merged_msa = "00000000-0000-0000-0000-0000000000aa".to_string();
        grammar
            .representative_msas
            .insert(merged_msa.clone(), msa.clone());
        // Insert two senses where the lexically earlier one uses a merged MSA alias.
        let s1 = "00000000-0000-0000-0000-000000000001".to_string();
        let s2 = "00000000-0000-0000-0000-000000000002".to_string();
        grammar
            .sense_msas
            .insert(s1.clone(), (entry.clone(), merged_msa));
        grammar
            .sense_msas
            .insert(s2.clone(), (entry.clone(), msa.clone()));
        grammar.sense_glosses.insert(s1.clone(), "FIRST".into());
        grammar.sense_glosses.insert(s2, "SECOND".into());

        let expected_sense = grammar
            .sense_msas
            .iter()
            .find_map(|(sg, (se, sm))| {
                (se == &entry && grammar.representative_msa(sm) == msa).then_some(sg.clone())
            })
            .expect("matching sense");
        assert_eq!(expected_sense, s1);

        let grammar_arc = std::sync::Arc::new(grammar);
        let session = Session::open(
            std::sync::Arc::clone(&grammar_arc),
            crate::GrammarSource {
                semantic_hash: "cd".repeat(32),
                writing_system_digest: None,
            },
            pg_parse::EngineConfig::cli(),
            crate::LoadReport::default(),
        );

        let probe_info = pg_grammar::model::MorphemeInfo {
            owner: Some(MorphemeOwner {
                entry_guid: entry,
                keys_by_infl_type: false,
            }),
            source_msa_guid: Some(msa),
            ..affix_info
        };
        let cached = session.grammars[0].constrain_cache();
        assert_eq!(
            cached.first_sense_and_gloss(&probe_info),
            (Some(s1), Some("FIRST".to_string()))
        );

        let bounds = Bounds::unbounded(&CancelToken::new());
        let root_entry = "00000000-0000-0000-0000-000000000040".to_string();
        for (order, root, compact) in [
            (
                ConstrainOrder::Firing,
                Some(ConstrainRootRef {
                    entry_guid: Some(root_entry.clone()),
                    ..Default::default()
                }),
                false,
            ),
            (
                ConstrainOrder::Firing,
                Some(ConstrainRootRef {
                    entry_guid: Some(root_entry),
                    ..Default::default()
                }),
                true,
            ),
            (ConstrainOrder::Surface, None, false),
            (ConstrainOrder::Surface, None, true),
        ] {
            let req = ConstrainRequest {
                root,
                order,
                compact,
                ..Default::default()
            };
            let fresh = ConstrainGrammarCache::build(&grammar_arc);
            let from_cached = run_slot(&session, 0, &req, &bounds).expect("cached run");
            let from_fresh =
                run_slot_with_cache(&session, 0, &fresh, &req, &bounds).expect("uncached run");
            assert_eq!(
                serde_json::to_value(&from_cached).unwrap(),
                serde_json::to_value(&from_fresh).unwrap()
            );
        }
    }

    #[test]
    fn prefix_can_reach_root_deduplicates_visited_states() {
        let mut grammar = load_kat_grammar();
        // Force a dead-end prefix slot: required slot at position 0 with no applicable rule.
        grammar.templates = vec![pg_grammar::model::AffixTemplateDef {
            source_guid: None,
            name: Some("dead-end-prefix".into()),
            is_final: true,
            required_syn_fs: pg_featstruct::FsId(0),
            slots: vec![pg_grammar::model::SlotDef {
                source_guid: None,
                name: Some("req-empty".into()),
                optional: false,
                zone: pg_grammar::model::TemplateSlotZone::Prefix,
                rules: Vec::new(),
            }],
        }];
        let cache = ConstrainGrammarCache::build(&grammar);
        let idx = GrammarIndex::new(&grammar, &cache);
        let bounds = Bounds::unbounded(&CancelToken::new());

        let dead_state = PrefixState {
            active_template: Some((0, 0)),
            used_counts: Vec::new(),
            applied_morphemes: Vec::new(),
        };
        let roots = vec![dead_state; lookahead::DEAD_END_LOOKAHEAD_MAX_STATES + 10];
        let mut work = 0usize;
        let reachable =
            prefix_can_reach_root(&idx, &roots, false, &bounds, &mut work).expect("bounded");
        assert!(!reachable, "duplicate dead-end states must return false");
        assert_eq!(
            work, 1,
            "duplicate PrefixStates must be expanded only once, got work={work}"
        );
    }

    #[test]
    fn prefix_state_inc_count_canonicalizes_order() {
        let mut a = PrefixState::initial();
        a.inc_count(MRuleId(5));
        a.inc_count(MRuleId(2));
        let mut b = PrefixState::initial();
        b.inc_count(MRuleId(2));
        b.inc_count(MRuleId(5));
        assert_eq!(a, b);
        let mut set = std::collections::HashSet::new();
        assert!(set.insert(a));
        assert!(!set.insert(b));
    }

    #[test]
    fn walk_state_obligatory_features_are_canonicalized_for_eq_and_hash() {
        use pg_featstruct::{FeatId, FeatureStruct};
        use pg_grammar::model::MprSet;

        let mut a = WalkState::from_root(
            0,
            FeatureStruct::default(),
            MprSet::from_bits(0),
            None,
            false,
        );
        let mut b = WalkState::from_root(
            0,
            FeatureStruct::default(),
            MprSet::from_bits(0),
            None,
            false,
        );
        a.record_obligatory_features(&[FeatId(9), FeatId(3), FeatId(9)]);
        b.record_obligatory_features(&[FeatId(3)]);
        b.record_obligatory_features(&[FeatId(9)]);

        assert_eq!(a.obligatory_features, vec![FeatId(3), FeatId(9)]);
        assert_eq!(a, b);
        let mut set = std::collections::HashSet::new();
        assert!(set.insert(a));
        assert!(!set.insert(b));
    }

    #[test]
    fn state_hash_separates_pending_only_and_hybrid_domains() {
        use pg_featstruct::FeatureStruct;
        use pg_grammar::model::MprSet;

        let states = vec![WalkState::from_root(
            0,
            FeatureStruct::default(),
            MprSet::from_bits(0),
            None,
            false,
        )];
        let pending = vec![MRuleId(42)];

        let h_walk = hash_walk_states(&states);
        let h_pending_only = hash_walk_states_with_pending(&states, &pending, false);
        let h_hybrid = hash_walk_states_with_pending(&states, &pending, true);
        let h_prefix = hash_prefix_states(&[PrefixState::initial()]);

        for h in [&h_walk, &h_pending_only, &h_hybrid, &h_prefix] {
            assert_eq!(h.len(), 16);
            assert!(h
                .chars()
                .all(|c| c.is_ascii_hexdigit() && !c.is_ascii_uppercase()));
        }
        assert_ne!(
            h_pending_only, h_hybrid,
            "Ok(None) pending-only and Ok(Some(...)) hybrid hashes must use distinct domain tags"
        );
        assert_ne!(h_walk, h_pending_only);
        assert_ne!(h_walk, h_hybrid);
        assert_ne!(h_walk, h_prefix);
    }

    #[test]
    fn pending_suffix_derivations_reports_cap_instead_of_silent_truncation() {
        use pg_grammar::model::{
            AffixAllomorphDef, AffixProcessRuleDef, AllomorphId, MorphRuleDef, MorphemeId, MprSet,
            ReduplicationHint, VarTable,
        };

        let mut grammar = load_kat_grammar();
        let empty_fs = pg_featstruct::FsId(0);
        let base_morpheme = grammar.morphemes[0].clone();
        let make_allo = |id: u32, key: String| AffixAllomorphDef {
            id: AllomorphId(id),
            xml_key: key,
            environments: Vec::new(),
            env_guids: Vec::new(),
            co_occurrence: Vec::new(),
            required_syn_fs: empty_fs,
            vars: VarTable::default(),
            required_mpr: MprSet::from_bits(0),
            excluded_mpr: MprSet::from_bits(0),
            out_mpr: MprSet::from_bits(0),
            redup_hint: ReduplicationHint::Suffix,
            lhs: Vec::new(),
            rhs: Vec::new(),
            properties: Vec::new(),
        };
        let make_rule = |morpheme: MorphemeId, allo_id: u32, key: String| AffixProcessRuleDef {
            morpheme,
            name: Some(key.clone()),
            blockable: false,
            partial_reason: None,
            max_apps: 1,
            required_syn_fs: empty_fs,
            out_syn_fs: empty_fs,
            obligatory_features: Vec::new(),
            required_stem_name: None,
            allomorphs: vec![make_allo(allo_id, key)],
            is_template_rule: false,
            is_clitic_rule: Some(false),
        };

        let mut new_mrules = Vec::new();
        let prefix_mrid = MRuleId(0);
        let prefix_morpheme = MorphemeId(grammar.morphemes.len() as u32);
        let mut p_info = base_morpheme.clone();
        p_info.source_msa_class = Some(FwClass::MoInflAffMsa);
        p_info.source_msa_guid = Some("prefix-msa".into());
        grammar.morphemes.push(p_info);
        let mut prefix_def = make_rule(prefix_morpheme, 0, "pfx".into());
        prefix_def.allomorphs[0].redup_hint = ReduplicationHint::Prefix;
        new_mrules.push(MorphRuleDef::AffixProcess(prefix_def));

        let mut stratum_mrules = Vec::new();
        for i in 0..(lookahead::PENDING_DERIV_MAX_STATES + 6) {
            let m_id = MorphemeId(grammar.morphemes.len() as u32);
            let mut m_info = base_morpheme.clone();
            m_info.source_msa_class = Some(FwClass::MoDerivAffMsa);
            m_info.source_msa_guid = Some(format!("deriv-msa-{i}"));
            grammar.morphemes.push(m_info);

            let mrid = MRuleId(new_mrules.len() as u32);
            new_mrules.push(MorphRuleDef::AffixProcess(make_rule(
                m_id,
                (i + 1) as u32,
                format!("deriv-{i}"),
            )));
            stratum_mrules.push(mrid);
        }

        grammar.mrules = new_mrules;
        // Put the prefix rule in a Prefix slot so `ConstrainGrammarCache::build` marks it as a prefix.
        grammar.templates = vec![pg_grammar::model::AffixTemplateDef {
            source_guid: None,
            name: Some("pfx-tmpl".into()),
            is_final: true,
            required_syn_fs: empty_fs,
            slots: vec![pg_grammar::model::SlotDef {
                source_guid: None,
                name: Some("pfx-slot".into()),
                optional: false,
                zone: pg_grammar::model::TemplateSlotZone::Prefix,
                rules: vec![prefix_mrid],
            }],
        }];
        grammar.strata[0].templates.clear();
        grammar.strata[0].mrules = stratum_mrules;

        let cache = ConstrainGrammarCache::build(&grammar);
        let idx = GrammarIndex::new(&grammar, &cache);
        assert!(idx.rule_is_prefix(prefix_mrid));
        let init = vec![WalkState::from_root(
            0,
            pg_featstruct::FeatureStruct::default(),
            MprSet::from_bits(0),
            None,
            false,
        )];
        let bounds = Bounds::unbounded(&CancelToken::new());
        let mut work = 0usize;
        let res = pending_suffix_derivations_for_prefixes(
            &idx,
            &init,
            &[prefix_mrid],
            true,
            false,
            false,
            &bounds,
            &mut work,
        )
        .expect("bounded");
        assert!(
            res.capped,
            "exceeding PENDING_DERIV_MAX_STATES must set capped = true"
        );
    }

    #[test]
    fn parsable_class_catalog_is_cached_and_matches_fresh_build() {
        let grammar = std::sync::Arc::new(load_kat_grammar());
        let session = Session::open(
            std::sync::Arc::clone(&grammar),
            crate::GrammarSource {
                semantic_hash: "ef".repeat(32),
                writing_system_digest: None,
            },
            pg_parse::EngineConfig::cli(),
            crate::LoadReport::default(),
        );
        let first = session.grammars[0]
            .parsable_class_catalog()
            .expect("cached catalog");
        let second = session.grammars[0]
            .parsable_class_catalog()
            .expect("cached catalog again");
        assert!(
            std::ptr::eq(first, second),
            "parsable_class_catalog must return the cached instance"
        );
        let fresh = pg_lexicon::ClassCatalog::of_parsable_roots(&grammar).expect("fresh catalog");
        assert_eq!(first.signatures(), fresh.signatures());
        assert_eq!(first.resolved_all(), fresh.resolved_all());
    }
}
