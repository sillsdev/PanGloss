//! Compile-time resolution of affix `CatalogMsa` semantics into versioned numeric `SemOp` bundles.
//!
//! Precedence per affix MSA (all POS-aware):
//! 1. FieldWorks `CatalogSourceId` + `FsFeatStruc` (including complex agreement containers
//!    `cSubjAgr`/`cObjAgr`/`cPossessorAgr`/`cErgAgr`/`cAbsAgr` and `FsSymFeatVal -> Vec<SemOp>`
//!    for portmanteau features).
//! 2. Optional flat compile-time override map (exact whole label -> `Vec<Vec<SemOp>>`,
//!    supporting ambiguous whole labels with no separator-less string-cutting DSL).
//! 3. Shipped POS-aware GOLD / UniMorph / Leipzig fallback table (including verified
//!    `EticGlossList.xml` gaps and standard `/` syncretism).
//!
//! Gated to non-wasm targets so default `pg-wasm` carries zero bytes of the compile-time tables.

use std::collections::BTreeMap;

use pg_grammar_model::catalog::{CatalogLexicon, CatalogMsaKind, CatalogPos};
use pg_grammar_model::sem_op::{
    SemClusivity, SemCompileWarning, SemNumber, SemOp, SemRole, SemWarningCode, IR_SCHEMA_VERSION,
};
use pg_snapshot::{Msa, Snapshot};

mod fw_features;
mod resolve;
mod std_tags;

#[cfg(test)]
mod tests;

/// Optional flat compile-time override map: exact whole label -> one or more `SemOp` alternatives.
pub type LabelOverrideMap = BTreeMap<String, Vec<Vec<SemOp>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum PosKind {
    Verb,
    Noun,
    Adjective,
}

/// Resolves semantic operations for every affix MSA on `catalog` in place without failing compilation.
pub fn compile_catalog_semantics(
    snapshot: &Snapshot,
    catalog: &mut CatalogLexicon,
    default_analysis_ws: Option<&str>,
) {
    let empty = LabelOverrideMap::new();
    compile_catalog_semantics_with_overrides(snapshot, catalog, default_analysis_ws, &empty);
}

/// Resolves semantic operations with an optional flat whole-label override map.
pub fn compile_catalog_semantics_with_overrides(
    snapshot: &Snapshot,
    catalog: &mut CatalogLexicon,
    default_analysis_ws: Option<&str>,
    overrides: &LabelOverrideMap,
) {
    let index = fw_features::FeatureIndex::new(&snapshot.feature_systems.morphosyntactic);
    let known_slots: std::collections::BTreeSet<&str> = snapshot
        .morphology
        .parts_of_speech
        .iter()
        .flat_map(collect_slot_guids)
        .collect();

    let pos_kinds: BTreeMap<String, PosKind> = catalog
        .parts_of_speech
        .iter()
        .filter_map(|(id, pos)| Some((id.clone(), pos_kind(pos)?)))
        .collect();

    let mut msa_by_id: BTreeMap<&str, &Msa> = BTreeMap::new();
    let mut gloss_by_msa: BTreeMap<&str, String> = BTreeMap::new();
    for entry in &snapshot.lexicon.entries {
        for msa in &entry.msas {
            msa_by_id.insert(msa.guid(), msa);
        }
        for sense in &entry.senses {
            if let Some(msa_id) = sense.msa.as_deref() {
                if let Some(gloss) = english_gloss(&sense.gloss, default_analysis_ws) {
                    gloss_by_msa.entry(msa_id).or_insert(gloss);
                }
            }
        }
    }

    let mut warnings: Vec<SemCompileWarning> = Vec::new();
    for entry in catalog.entries.values_mut() {
        for msa in &mut entry.msas {
            if msa.kind == CatalogMsaKind::Stem {
                continue;
            }
            let raw_msa = msa_by_id.get(msa.id.as_str()).copied();
            let is_deriv = msa.kind == CatalogMsaKind::Derivational;
            let pos = msa
                .part_of_speech
                .as_deref()
                .or(msa.from_part_of_speech.as_deref())
                .or(msa.to_part_of_speech.as_deref())
                .and_then(|id| pos_kinds.get(id).copied());
            let gloss = gloss_by_msa.get(msa.id.as_str()).map(String::as_str);

            if let Some(Msa::Inflectional { slots, .. }) = raw_msa {
                for slot_guid in slots {
                    if !known_slots.contains(slot_guid.as_str()) {
                        warnings.push(SemCompileWarning {
                            code: SemWarningCode::UnknownSlot,
                            msa_id: Some(msa.id.clone()),
                            raw: Some(slot_guid.clone()),
                            message: format!("MSA {} references unknown slot {slot_guid}", msa.id),
                        });
                    }
                }
            }

            let compiled = resolve::resolve_one_msa(
                &index,
                &msa.id,
                raw_msa,
                gloss,
                pos,
                is_deriv,
                overrides,
                &mut warnings,
            );
            msa.sem_ops = Some(compiled);
        }
    }

    catalog.ir_schema_version = Some(IR_SCHEMA_VERSION);
    catalog.sem_compile_warnings = warnings;
}

fn collect_slot_guids(pos: &pg_snapshot::PartOfSpeech) -> Vec<&str> {
    let mut out: Vec<&str> = pos.affix_slots.iter().map(|s| s.guid.as_str()).collect();
    for child in &pos.children {
        out.extend(collect_slot_guids(child));
    }
    out
}

fn english_gloss(forms: &[pg_snapshot::WsForm], default_ws: Option<&str>) -> Option<String> {
    let pick = forms
        .iter()
        .find(|wf| wf.ws.eq_ignore_ascii_case("en") && !wf.form.trim().is_empty())
        .or_else(|| {
            forms.iter().find(|wf| {
                wf.ws
                    .split('-')
                    .next()
                    .is_some_and(|l| l.eq_ignore_ascii_case("en"))
                    && !wf.form.trim().is_empty()
            })
        })
        .or_else(|| {
            default_ws.and_then(|ws| {
                forms
                    .iter()
                    .find(|wf| wf.ws.eq_ignore_ascii_case(ws) && !wf.form.trim().is_empty())
            })
        })?;
    Some(pick.form.trim().to_string())
}

fn pos_kind(pos: &CatalogPos) -> Option<PosKind> {
    if let Some(cat) = pos.catalog_source_id.as_deref() {
        match cat {
            "Verb" => return Some(PosKind::Verb),
            "Noun" | "ProperNoun" => return Some(PosKind::Noun),
            "Adjective" => return Some(PosKind::Adjective),
            _ => {}
        }
    }
    let name = pos
        .name
        .get("en")
        .or_else(|| pos.name.values().next())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match name.rsplit(' ').next() {
        Some("verb") => return Some(PosKind::Verb),
        Some("noun") => return Some(PosKind::Noun),
        Some("adjective") => return Some(PosKind::Adjective),
        _ => {}
    }
    let abbr = pos
        .abbr
        .get("en")
        .or_else(|| pos.abbr.values().next())
        .map(|s| s.to_ascii_lowercase())
        .unwrap_or_default();
    match abbr.as_str() {
        "v" | "vt" | "vi" => Some(PosKind::Verb),
        "n" | "nprop" => Some(PosKind::Noun),
        "adj" => Some(PosKind::Adjective),
        _ => None,
    }
}

fn is_participant_op(op: SemOp) -> bool {
    matches!(
        op,
        SemOp::Person { .. }
            | SemOp::Number { .. }
            | SemOp::LooseNumber { .. }
            | SemOp::Gender { .. }
            | SemOp::Clusivity { .. }
            | SemOp::LooseClusivity { .. }
    )
}

fn op_role(op: SemOp) -> Option<SemRole> {
    match op {
        SemOp::Person { role, .. }
        | SemOp::Number { role, .. }
        | SemOp::Gender { role, .. }
        | SemOp::Clusivity { role, .. } => Some(role),
        SemOp::LooseNumber { .. } | SemOp::LooseClusivity { .. } => Some(SemRole::Unspecified),
        _ => None,
    }
}

fn op_family(op: SemOp) -> u16 {
    match op {
        SemOp::Number { .. } | SemOp::LooseNumber { .. } => SemOp::Number {
            role: SemRole::Unspecified,
            value: SemNumber::Singular,
        }
        .code(),
        SemOp::Clusivity { .. } | SemOp::LooseClusivity { .. } => SemOp::Clusivity {
            role: SemRole::Unspecified,
            value: SemClusivity::Inclusive,
        }
        .code(),
        _ => op.code(),
    }
}

pub(super) fn has_dimension(existing: &[SemOp], candidate: SemOp) -> bool {
    let cand_family = op_family(candidate);
    if is_participant_op(candidate) && op_role(candidate) == Some(SemRole::Unspecified) {
        return existing.iter().any(|&op| {
            is_participant_op(op)
                && (op_family(op) == cand_family
                    || op_role(op).is_some_and(|r| r != SemRole::Unspecified))
        });
    }
    let cand_role = op_role(candidate);
    existing
        .iter()
        .any(|&op| op_family(op) == cand_family && op_role(op) == cand_role)
}

pub(super) fn dedup_preserve(ops: &mut Vec<SemOp>) {
    let mut out = Vec::with_capacity(ops.len());
    for op in ops.drain(..) {
        if !out.contains(&op) {
            out.push(op);
        }
    }
    *ops = out;
}

pub(super) fn apply_container_role(ops: &mut [SemOp], role: SemRole) {
    if role == SemRole::Unspecified {
        return;
    }
    for op in ops {
        *op = match *op {
            SemOp::Person {
                role: SemRole::Unspecified,
                value,
            } => SemOp::Person { role, value },
            SemOp::Number {
                role: SemRole::Unspecified,
                value,
            }
            | SemOp::LooseNumber { value } => SemOp::Number { role, value },
            SemOp::Gender {
                role: SemRole::Unspecified,
                value,
            } => SemOp::Gender { role, value },
            SemOp::Clusivity {
                role: SemRole::Unspecified,
                value,
            }
            | SemOp::LooseClusivity { value } => SemOp::Clusivity { role, value },
            other => other,
        };
    }
}
