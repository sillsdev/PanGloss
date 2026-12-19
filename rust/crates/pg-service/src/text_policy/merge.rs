//! Three-layer sparse delta merge (`default` -> `pgpack` -> `workspace`) and provenance tracking.

use crate::envelope::{ErrorBody, ErrorCode};

use super::{
    EffectiveTextPolicy, EquivalenceRule, EquivalencesDelta, ListDelta, PolicyOrigin,
    TextPolicyDelta, TextPolicyProvenance, TextPolicySnapshot, MAX_EQUIVALENCES, MAX_LIST_ENTRIES,
};

#[inline(never)]
fn refuse_msg(msg: &str) -> ErrorBody {
    ErrorBody::new(ErrorCode::BadRequest, msg)
}

#[inline(never)]
fn refuse_over_limit(field: &str) -> ErrorBody {
    let mut msg = String::from("text policy: \"");
    msg.push_str(field);
    msg.push_str("\" exceeds maximum entries after merge");
    ErrorBody::new(ErrorCode::BadRequest, msg)
}

fn apply_list_delta(
    target: &mut Vec<String>,
    delta: &ListDelta,
    field: &str,
) -> Result<(), ErrorBody> {
    match delta {
        ListDelta::Replace(items) => {
            let mut next = Vec::with_capacity(items.len());
            for item in items {
                if !next.contains(item) {
                    next.push(item.clone());
                }
            }
            if next.len() > MAX_LIST_ENTRIES {
                return Err(refuse_over_limit(field));
            }
            *target = next;
        }
        ListDelta::Modify { add, remove } => {
            if !remove.is_empty() {
                target.retain(|existing| !remove.iter().any(|r| r == existing));
            }
            for item in add {
                if !target.contains(item) {
                    target.push(item.clone());
                }
            }
            if target.len() > MAX_LIST_ENTRIES {
                return Err(refuse_over_limit(field));
            }
        }
    }
    Ok(())
}

fn apply_equivalences_delta(
    target: &mut Vec<EquivalenceRule>,
    delta: &EquivalencesDelta,
) -> Result<(), ErrorBody> {
    match delta {
        EquivalencesDelta::Replace(rules) => {
            if rules.len() > MAX_EQUIVALENCES {
                return Err(refuse_over_limit("normalization.equivalences"));
            }
            *target = rules.clone();
        }
        EquivalencesDelta::Modify { add, remove } => {
            if !remove.is_empty() {
                target.retain(|rule| !remove.iter().any(|id| id == &rule.id));
            }
            for rule in add {
                if target
                    .iter()
                    .any(|r| r.id == rule.id || r.from == rule.from)
                {
                    return Err(refuse_msg(
                        "text policy: duplicate equivalence \"id\" or \"from\" after merge",
                    ));
                }
                target.push(rule.clone());
            }
            if target.len() > MAX_EQUIVALENCES {
                return Err(refuse_over_limit("normalization.equivalences"));
            }
        }
    }
    Ok(())
}

fn set_opt_str(
    slot: &mut Option<String>,
    prov: &mut PolicyOrigin,
    src: &Option<String>,
    origin: PolicyOrigin,
) {
    if let Some(value) = src {
        *slot = Some(value.clone());
        *prov = origin;
    }
}

fn set_bool(dst: &mut bool, prov: &mut PolicyOrigin, src: Option<bool>, origin: PolicyOrigin) {
    if let Some(value) = src {
        *dst = value;
        *prov = origin;
    }
}

/// Applies one sparse `delta` at `origin` onto `effective` and `provenance`.
pub fn apply_delta(
    effective: &mut EffectiveTextPolicy,
    provenance: &mut TextPolicyProvenance,
    delta: &TextPolicyDelta,
    origin: PolicyOrigin,
) -> Result<(), ErrorBody> {
    set_opt_str(
        &mut effective.language,
        &mut provenance.language,
        &delta.language,
        origin,
    );
    set_opt_str(
        &mut effective.pack.url,
        &mut provenance.pack.url,
        &delta.pack_url,
        origin,
    );
    set_opt_str(
        &mut effective.pack.sha256,
        &mut provenance.pack.sha256,
        &delta.pack_sha256,
        origin,
    );
    set_opt_str(
        &mut effective.normalization.case_locale,
        &mut provenance.normalization.case_locale,
        &delta.case_locale,
        origin,
    );
    if let Some(value) = delta.unicode {
        effective.normalization.unicode = value;
        provenance.normalization.unicode = origin;
    }
    if let Some(value) = delta.case_policy {
        effective.normalization.case_policy = value;
        provenance.normalization.case_policy = origin;
    }
    if let Some(eq_delta) = &delta.equivalences {
        apply_equivalences_delta(&mut effective.normalization.equivalences, eq_delta)?;
        provenance.normalization.equivalences = origin;
    }
    if let Some(joiners_delta) = &delta.joiners {
        apply_list_delta(
            &mut effective.segmentation.joiners,
            joiners_delta,
            "segmentation.joiners",
        )?;
        provenance.segmentation.joiners = origin;
    }
    if let Some(edge_delta) = &delta.strippable_edge_chars {
        apply_list_delta(
            &mut effective.segmentation.strippable_edge_chars,
            edge_delta,
            "segmentation.strippable_edge_chars",
        )?;
        provenance.segmentation.strippable_edge_chars = origin;
    }

    let nwr = &mut effective.non_word_rules;
    let nwr_p = &mut provenance.non_word_rules;
    let d = &delta.non_word_rules;
    set_bool(
        &mut nwr.no_letter,
        &mut nwr_p.no_letter,
        d.no_letter,
        origin,
    );
    set_bool(&mut nwr.urls, &mut nwr_p.urls, d.urls, origin);
    set_bool(&mut nwr.emails, &mut nwr_p.emails, d.emails, origin);
    set_bool(&mut nwr.mentions, &mut nwr_p.mentions, d.mentions, origin);
    set_bool(&mut nwr.hashtags, &mut nwr_p.hashtags, d.hashtags, origin);
    set_bool(
        &mut nwr.paths_and_dates,
        &mut nwr_p.paths_and_dates,
        d.paths_and_dates,
        origin,
    );
    set_bool(&mut nwr.all_caps, &mut nwr_p.all_caps, d.all_caps, origin);
    set_bool(
        &mut nwr.camel_case,
        &mut nwr_p.camel_case,
        d.camel_case,
        origin,
    );
    set_bool(
        &mut nwr.snake_case,
        &mut nwr_p.snake_case,
        d.snake_case,
        origin,
    );
    set_bool(
        &mut nwr.digit_mixed,
        &mut nwr_p.digit_mixed,
        d.digit_mixed,
        origin,
    );
    set_bool(
        &mut nwr.emoji_mixed,
        &mut nwr_p.emoji_mixed,
        d.emoji_mixed,
        origin,
    );
    if let Some(value) = d.all_caps_min_len {
        nwr.all_caps_min_len = value;
        nwr_p.all_caps_min_len = origin;
    }

    if let Some(cl_delta) = &delta.contact_languages {
        apply_list_delta(
            &mut effective.contact_languages.ordered,
            cl_delta,
            "contact_languages.ordered",
        )?;
        provenance.contact_languages.ordered = origin;
    }

    Ok(())
}

/// Merges Layer 1 (`default`), optional Layer 2 (`pgpack`), and optional Layer 3 (`workspace`).
pub fn merge_policy(
    pgpack_baseline: Option<&TextPolicyDelta>,
    workspace_override: Option<&TextPolicyDelta>,
) -> Result<(EffectiveTextPolicy, TextPolicyProvenance), ErrorBody> {
    let mut effective = EffectiveTextPolicy::default();
    let mut provenance = TextPolicyProvenance::default();
    if let Some(base) = pgpack_baseline {
        apply_delta(&mut effective, &mut provenance, base, PolicyOrigin::Pgpack)?;
    }
    if let Some(ws) = workspace_override {
        apply_delta(&mut effective, &mut provenance, ws, PolicyOrigin::Workspace)?;
    }
    Ok((effective, provenance))
}

/// Builds an immutable [`TextPolicySnapshot`] from the two optional override layers.
pub fn build_snapshot(
    pgpack_baseline: Option<&TextPolicyDelta>,
    workspace_override: Option<&TextPolicyDelta>,
) -> Result<TextPolicySnapshot, ErrorBody> {
    let (effective, provenance) = merge_policy(pgpack_baseline, workspace_override)?;
    let source_sha256 = effective.canonical_sha256();
    let stamp_sha256 = (!effective.is_default()).then(|| source_sha256.clone());
    Ok(TextPolicySnapshot {
        effective,
        provenance,
        source_sha256,
        stamp_sha256,
        has_pgpack_baseline: pgpack_baseline.is_some(),
        has_workspace_override: workspace_override.is_some(),
    })
}
