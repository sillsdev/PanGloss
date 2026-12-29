//! Compile-time resolution of affix `CatalogMsa` semantics into versioned numeric `SemOp` bundles.
//!
//! Precedence per affix MSA (all POS-aware):
//! 1. FieldWorks `CatalogSourceId` + `FsFeatStruc` (including complex agreement containers
//!    `cSubjAgr`/`cObjAgr`/`cPossessorAgr`/`cErgAgr`/`cAbsAgr` and `FsSymFeatVal -> Vec<SemOp>`
//!    for portmanteau features).
//! 2. Shipped POS-aware GOLD / UniMorph / Leipzig fallback table (including verified
//!    `EticGlossList.xml` gaps and standard `/` syncretism).
//! 3. Optional flat compile-time override map (exact whole label -> `Vec<Vec<SemOp>>`,
//!    supporting ambiguous whole labels with no separator-less string-cutting DSL).
//!
//! Gated to non-wasm targets so default `pg-wasm` carries zero bytes of the compile-time tables.

use std::collections::BTreeMap;

use pg_grammar_model::catalog::{CatalogLexicon, CatalogMsaKind, CatalogPos};
use pg_grammar_model::sem_op::{
    CompiledMsaSemantics, SemAspect, SemCase, SemClauseLink, SemClusivity, SemCompileWarning,
    SemConcord, SemDefiniteness, SemDegree, SemDerivOp, SemGender, SemMood, SemNumber, SemOp,
    SemOpSource, SemPerson, SemRole, SemTense, SemVoiceFocus, SemWarningCode, IR_SCHEMA_VERSION,
};
use pg_snapshot::{
    ClosedFeature, ComplexFeature, FeatureStructure, FeatureStructureType, FeatureValueKind,
    FeatureValueSymbol, Msa, Snapshot,
};

/// Optional flat compile-time override map: exact whole label -> one or more `SemOp` alternatives.
pub type LabelOverrideMap = BTreeMap<String, Vec<Vec<SemOp>>>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PosKind {
    Verb,
    Noun,
    Adjective,
}

/// Resolves semantic operations for every affix MSA on `catalog` in place.
///
/// Never fails compilation: unknown tags, catalog IDs, slots, or missing glosses emit structured
/// [`SemCompileWarning`] entries on `catalog.sem_compile_warnings`.
pub fn compile_catalog_semantics(
    snapshot: &Snapshot,
    catalog: &mut CatalogLexicon,
    default_analysis_ws: Option<&str>,
) {
    let empty = LabelOverrideMap::new();
    compile_catalog_semantics_with_overrides(snapshot, catalog, default_analysis_ws, &empty);
}

/// Same as [`compile_catalog_semantics`], with an optional flat whole-label override map.
pub fn compile_catalog_semantics_with_overrides(
    snapshot: &Snapshot,
    catalog: &mut CatalogLexicon,
    default_analysis_ws: Option<&str>,
    overrides: &LabelOverrideMap,
) {
    let index = FeatureIndex::new(&snapshot.feature_systems.morphosyntactic);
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

    // Build quick lookup from MSA guid -> &Msa and MSA guid -> best English gloss from senses.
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

            // Report unknown slot GUIDs without failing compilation.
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

            let compiled = resolve_one_msa(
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

struct FeatureIndex<'a> {
    closed: BTreeMap<&'a str, &'a ClosedFeature>,
    values: BTreeMap<&'a str, (&'a ClosedFeature, &'a FeatureValueSymbol)>,
    complex: BTreeMap<&'a str, &'a ComplexFeature>,
    types: BTreeMap<&'a str, &'a FeatureStructureType>,
}

impl<'a> FeatureIndex<'a> {
    fn new(fs: &'a pg_snapshot::FeatureSystem) -> Self {
        let mut closed = BTreeMap::new();
        let mut values = BTreeMap::new();
        for f in &fs.closed_features {
            closed.insert(f.guid.as_str(), f);
            for v in &f.values {
                values.insert(v.guid.as_str(), (f, v));
            }
        }
        let complex = fs
            .complex_features
            .iter()
            .map(|c| (c.guid.as_str(), c))
            .collect();
        let types = fs
            .feature_structure_types
            .iter()
            .map(|t| (t.guid.as_str(), t))
            .collect();
        Self {
            closed,
            values,
            complex,
            types,
        }
    }

    fn container_role(&self, complex: &ComplexFeature) -> Option<ContainerKind> {
        let cat = complex.catalog_source_id.as_deref().or_else(|| {
            complex
                .feature_type
                .as_deref()
                .and_then(|tid| self.types.get(tid))
                .and_then(|t| t.catalog_source_id.as_deref())
        })?;
        match cat {
            "cSubjAgr" | "tSubjAgr" => Some(ContainerKind::Role(SemRole::Who)),
            "cObjAgr" | "tObjAgr" => Some(ContainerKind::Role(SemRole::Whom)),
            "cPossessorAgr" | "tPossessorAgr" => Some(ContainerKind::Role(SemRole::Owner)),
            "cErgAgr" | "tErgAgr" => Some(ContainerKind::Role(SemRole::Erg)),
            "cAbsAgr" | "tAbsAgr" => Some(ContainerKind::Role(SemRole::Abs)),
            "cAdjAgr" | "tAdjAgr" | "cNounAgr" | "tNounAgr" | "cArtAgr" | "tArtAgr" | "cProAgr"
            | "tProAgr" => Some(ContainerKind::Concord),
            _ => None,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ContainerKind {
    Role(SemRole),
    Concord,
}

#[allow(clippy::too_many_arguments)]
fn resolve_one_msa(
    index: &FeatureIndex<'_>,
    msa_id: &str,
    raw_msa: Option<&Msa>,
    gloss: Option<&str>,
    pos: Option<PosKind>,
    is_deriv: bool,
    overrides: &LabelOverrideMap,
    warnings: &mut Vec<SemCompileWarning>,
) -> CompiledMsaSemantics {
    // 1. FieldWorks CatalogSourceId + FsFeatStruc (for MoInflAffMsa.InflFeats).
    let mut fw_ops: Vec<SemOp> = Vec::new();
    let mut had_fw_semantic = false;
    if let Some(Msa::Inflectional {
        features: Some(fs), ..
    }) = raw_msa
    {
        extract_fs_ops(
            index,
            fs,
            ContainerKind::Role(SemRole::Unspecified),
            pos,
            is_deriv,
            msa_id,
            &mut fw_ops,
            warnings,
        );
        if !fw_ops.is_empty() {
            had_fw_semantic = true;
        }
    }

    // 2. Shipped POS-aware GOLD / UniMorph / Leipzig fallback table on gloss.
    let gloss_clean = gloss.map(str::trim).filter(|s| !s.is_empty());
    let std_alts = gloss_clean.and_then(|g| parse_std_label(g, pos, is_deriv));

    // Merge missing dimensions from standard tags when FW features are partial.
    if had_fw_semantic {
        if let Some(alts) = std_alts {
            if alts.len() == 1 {
                let mut merged = fw_ops.clone();
                for op in &alts[0] {
                    if !has_dimension(&merged, *op) {
                        merged.push(*op);
                    }
                }
                dedup_preserve(&mut merged);
                return CompiledMsaSemantics {
                    alternatives: vec![merged],
                    source: SemOpSource::FwCatalogId,
                    ambiguous: false,
                    unmapped_reason: None,
                };
            }
            // Ambiguous gloss alongside partial FW features: expand each alternative.
            let mut combined = Vec::new();
            for alt in alts {
                let mut merged = fw_ops.clone();
                for op in alt {
                    if !has_dimension(&merged, op) {
                        merged.push(op);
                    }
                }
                dedup_preserve(&mut merged);
                combined.push(merged);
            }
            warnings.push(SemCompileWarning {
                code: SemWarningCode::AmbiguousTag,
                msa_id: Some(msa_id.to_string()),
                raw: gloss_clean.map(str::to_string),
                message: format!(
                    "MSA {msa_id} label {:?} has {} alternatives",
                    gloss_clean.unwrap_or_default(),
                    combined.len()
                ),
            });
            return CompiledMsaSemantics {
                alternatives: combined,
                source: SemOpSource::FwCatalogId,
                ambiguous: true,
                unmapped_reason: None,
            };
        }
        dedup_preserve(&mut fw_ops);
        return CompiledMsaSemantics {
            alternatives: vec![fw_ops],
            source: SemOpSource::FwCatalogId,
            ambiguous: false,
            unmapped_reason: None,
        };
    }

    if let Some(alts) = std_alts {
        let ambiguous = alts.len() > 1;
        if ambiguous {
            warnings.push(SemCompileWarning {
                code: SemWarningCode::AmbiguousTag,
                msa_id: Some(msa_id.to_string()),
                raw: gloss_clean.map(str::to_string),
                message: format!(
                    "MSA {msa_id} label {:?} resolves to {} ambiguous alternatives",
                    gloss_clean.unwrap_or_default(),
                    alts.len()
                ),
            });
        }
        return CompiledMsaSemantics {
            alternatives: alts,
            source: SemOpSource::StdTag,
            ambiguous,
            unmapped_reason: None,
        };
    }

    // 3. Optional flat compile-time override table (exact whole label -> Vec<Vec<SemOp>>).
    if let Some(g) = gloss_clean {
        if let Some(alts) = overrides.get(g).filter(|a| !a.is_empty()) {
            let ambiguous = alts.len() > 1;
            if ambiguous {
                warnings.push(SemCompileWarning {
                    code: SemWarningCode::AmbiguousTag,
                    msa_id: Some(msa_id.to_string()),
                    raw: Some(g.to_string()),
                    message: format!(
                        "MSA {msa_id} override label {g:?} resolves to {} ambiguous alternatives",
                        alts.len()
                    ),
                });
            }
            return CompiledMsaSemantics {
                alternatives: alts.clone(),
                source: SemOpSource::OverrideMap,
                ambiguous,
                unmapped_reason: None,
            };
        }
    }

    // Unmapped: emit structured compile warning without failing compilation.
    let (code, msg) = match gloss_clean {
        None => (
            SemWarningCode::MissingFwGloss,
            format!("MSA {msa_id} has no catalog-tagged features and no English gloss"),
        ),
        Some(g) => (
            SemWarningCode::UnmappedTag,
            format!("MSA {msa_id} label {g:?} is not mapped to any SemOp"),
        ),
    };
    warnings.push(SemCompileWarning {
        code,
        msa_id: Some(msa_id.to_string()),
        raw: gloss_clean.map(str::to_string),
        message: msg,
    });
    CompiledMsaSemantics {
        alternatives: Vec::new(),
        source: SemOpSource::Unmapped,
        ambiguous: false,
        unmapped_reason: Some(code),
    }
}

fn has_dimension(existing: &[SemOp], candidate: SemOp) -> bool {
    existing.iter().any(|op| {
        if op.code() != candidate.code() {
            return false;
        }
        match (op, candidate) {
            (SemOp::Person { role: a, .. }, SemOp::Person { role: b, .. })
            | (SemOp::Number { role: a, .. }, SemOp::Number { role: b, .. })
            | (SemOp::Gender { role: a, .. }, SemOp::Gender { role: b, .. })
            | (SemOp::Clusivity { role: a, .. }, SemOp::Clusivity { role: b, .. }) => *a == b,
            _ => true,
        }
    })
}

fn dedup_preserve(ops: &mut Vec<SemOp>) {
    let mut out = Vec::with_capacity(ops.len());
    for op in ops.drain(..) {
        if !out.contains(&op) {
            out.push(op);
        }
    }
    *ops = out;
}

#[allow(clippy::too_many_arguments)]
fn extract_fs_ops(
    index: &FeatureIndex<'_>,
    fs: &FeatureStructure,
    container: ContainerKind,
    pos: Option<PosKind>,
    is_deriv: bool,
    msa_id: &str,
    out: &mut Vec<SemOp>,
    warnings: &mut Vec<SemCompileWarning>,
) {
    for fv in &fs.values {
        match &fv.value {
            FeatureValueKind::Complex { value: nested } => {
                let Some(complex) = index.complex.get(fv.feature.as_str()).copied() else {
                    warnings.push(SemCompileWarning {
                        code: SemWarningCode::UnknownFeature,
                        msa_id: Some(msa_id.to_string()),
                        raw: Some(fv.feature.clone()),
                        message: format!(
                            "MSA {msa_id} references unknown complex feature {}",
                            fv.feature
                        ),
                    });
                    continue;
                };
                match index.container_role(complex) {
                    Some(kind) => {
                        extract_fs_ops(index, nested, kind, pos, is_deriv, msa_id, out, warnings)
                    }
                    None => {
                        if let Some(cat) = complex.catalog_source_id.as_deref() {
                            warnings.push(SemCompileWarning {
                                code: SemWarningCode::UnknownCatalogId,
                                msa_id: Some(msa_id.to_string()),
                                raw: Some(cat.to_string()),
                                message: format!(
                                    "MSA {msa_id} complex feature has unrecognized CatalogSourceId {cat:?}"
                                ),
                            });
                        }
                    }
                }
            }
            FeatureValueKind::Closed { value: val_guid } => {
                let Some((feat, sym)) = index.values.get(val_guid.as_str()).copied() else {
                    if !index.closed.contains_key(fv.feature.as_str()) {
                        warnings.push(SemCompileWarning {
                            code: SemWarningCode::UnknownFeature,
                            msa_id: Some(msa_id.to_string()),
                            raw: Some(fv.feature.clone()),
                            message: format!(
                                "MSA {msa_id} references unknown closed feature {}",
                                fv.feature
                            ),
                        });
                    }
                    continue;
                };
                let ops = resolve_closed_value(feat, sym, container, pos, is_deriv);
                match ops {
                    Some(list) => out.extend(list),
                    None => {
                        // Only warn for unrecognized catalog IDs; leave untagged morphotactic flags silent.
                        if let Some(cat) = sym.catalog_source_id.as_deref() {
                            warnings.push(SemCompileWarning {
                                code: SemWarningCode::UnknownCatalogId,
                                msa_id: Some(msa_id.to_string()),
                                raw: Some(cat.to_string()),
                                message: format!(
                                    "MSA {msa_id} value has unrecognized CatalogSourceId {cat:?}"
                                ),
                            });
                        } else if let Some(fcat) = feat.catalog_source_id.as_deref() {
                            if !sym.gloss_abbreviation.trim().is_empty() {
                                warnings.push(SemCompileWarning {
                                    code: SemWarningCode::UnmappedTag,
                                    msa_id: Some(msa_id.to_string()),
                                    raw: Some(sym.gloss_abbreviation.clone()),
                                    message: format!(
                                        "MSA {msa_id} feature {fcat} value gloss {:?} is unmapped",
                                        sym.gloss_abbreviation
                                    ),
                                });
                            }
                        }
                    }
                }
            }
        }
    }
}

fn resolve_closed_value(
    feat: &ClosedFeature,
    sym: &FeatureValueSymbol,
    container: ContainerKind,
    pos: Option<PosKind>,
    is_deriv: bool,
) -> Option<Vec<SemOp>> {
    // Inside adjective/noun/article/pronoun concord containers, emit transparent concord.
    if container == ContainerKind::Concord {
        let kind = match feat.catalog_source_id.as_deref() {
            Some("fCase") => SemConcord::Case,
            Some("fNum") => SemConcord::Number,
            Some("fGender") => SemConcord::Gender,
            Some("fClass" | "fBantuClass" | "fBantuSg" | "fBantuPl" | "fBantuMany") => {
                SemConcord::NounClass
            }
            Some("fDefiniteness") => SemConcord::Definiteness,
            Some("fPers") => SemConcord::Person,
            _ => return None,
        };
        return Some(vec![SemOp::Concord { kind }]);
    }

    let role = match container {
        ContainerKind::Role(r) => r,
        ContainerKind::Concord => SemRole::Unspecified,
    };

    // 1a. Exact (feature CatalogSourceId, value CatalogSourceId) lookup.
    if let (Some(fcat), Some(vcat)) = (
        feat.catalog_source_id.as_deref(),
        sym.catalog_source_id.as_deref(),
    ) {
        if let Some(ops) = map_etic_catalog(fcat, vcat, role, pos) {
            return Some(ops);
        }
    }

    // 1b. Value CatalogSourceId alone (some projects stamp value ID without feature ID).
    if let Some(vcat) = sym.catalog_source_id.as_deref() {
        if let Some(ops) = map_etic_value_only(vcat, role, pos) {
            return Some(ops);
        }
    }

    // 1c. Portmanteau / gloss-tagged FsSymFeatVal -> Vec<SemOp> via GlossAbbreviation.
    let ga = sym.gloss_abbreviation.trim();
    if !ga.is_empty() {
        if let Some(mut alts) = parse_std_label(ga, pos, is_deriv) {
            if alts.len() == 1 {
                let mut ops = alts.pop().unwrap_or_default();
                apply_container_role(&mut ops, role);
                return Some(ops);
            }
        }
    }

    None
}

fn apply_container_role(ops: &mut [SemOp], role: SemRole) {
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

fn map_etic_catalog(
    feat: &str,
    val: &str,
    role: SemRole,
    pos: Option<PosKind>,
) -> Option<Vec<SemOp>> {
    let op = match (feat, val) {
        ("fPers", "v1") => SemOp::Person {
            role,
            value: SemPerson::First,
        },
        ("fPers", "v1Ex") => {
            return Some(vec![
                SemOp::Person {
                    role,
                    value: SemPerson::First,
                },
                if role == SemRole::Unspecified {
                    SemOp::LooseClusivity {
                        value: SemClusivity::Exclusive,
                    }
                } else {
                    SemOp::Clusivity {
                        role,
                        value: SemClusivity::Exclusive,
                    }
                },
            ]);
        }
        ("fPers", "v1Incl") => {
            return Some(vec![
                SemOp::Person {
                    role,
                    value: SemPerson::First,
                },
                if role == SemRole::Unspecified {
                    SemOp::LooseClusivity {
                        value: SemClusivity::Inclusive,
                    }
                } else {
                    SemOp::Clusivity {
                        role,
                        value: SemClusivity::Inclusive,
                    }
                },
            ]);
        }
        ("fPers", "v2") => SemOp::Person {
            role,
            value: SemPerson::Second,
        },
        ("fPers", "v3") => SemOp::Person {
            role,
            value: SemPerson::Third,
        },
        ("fPers", "v3Prox") => SemOp::Person {
            role,
            value: SemPerson::ThirdProx,
        },
        ("fPers", "v3Obv") => SemOp::Person {
            role,
            value: SemPerson::ThirdObv,
        },
        ("fNum", "vSg") => num_op(role, SemNumber::Singular),
        ("fNum", "vPl") => num_op(role, SemNumber::Plural),
        ("fNum", "vDual") => num_op(role, SemNumber::Dual),
        ("fNum", "vTrial") => num_op(role, SemNumber::Trial),
        ("fNum", "vPaucal") => num_op(role, SemNumber::Paucal),
        ("fGender", "vMasc") => SemOp::Gender {
            role,
            value: SemGender::Masculine,
        },
        ("fGender", "vFem") => SemOp::Gender {
            role,
            value: SemGender::Feminine,
        },
        ("fGender", "vNeut") => SemOp::Gender {
            role,
            value: SemGender::Neuter,
        },
        ("fClass", "vAnim") => SemOp::Gender {
            role,
            value: SemGender::Animate,
        },
        ("fClass", "vInanim") => SemOp::Gender {
            role,
            value: SemGender::Inanimate,
        },
        ("fClass", "vHum") => SemOp::Gender {
            role,
            value: SemGender::Human,
        },
        ("fClass" | "fBantuClass" | "fBantuSg" | "fBantuPl" | "fBantuMany", _) => SemOp::Concord {
            kind: SemConcord::NounClass,
        },
        ("fDefiniteness", "vDefIdent" | "vDef") => SemOp::Definiteness {
            value: SemDefiniteness::Definite,
        },
        ("fDefiniteness", "vIndef") => SemOp::Definiteness {
            value: SemDefiniteness::Indefinite,
        },
        ("fDefiniteness", "vSpec") => SemOp::Definiteness {
            value: SemDefiniteness::Specific,
        },
        ("fDefiniteness", "vNonSpec") => SemOp::Definiteness {
            value: SemDefiniteness::NonSpecific,
        },
        ("fTense", "vPst") => SemOp::Tense {
            value: SemTense::Past,
        },
        ("fTense", "vPret") => SemOp::Tense {
            value: SemTense::Preterite,
        },
        ("fTense", "vPres") => SemOp::Tense {
            value: SemTense::Present,
        },
        ("fTense", "vFut") => SemOp::Tense {
            value: SemTense::Future,
        },
        ("fTense", "vNonPst") => SemOp::Tense {
            value: SemTense::NonPast,
        },
        ("fTense", "vNonFut") => SemOp::Tense {
            value: SemTense::NonFuture,
        },
        ("fTense", "vRemPst") => SemOp::Tense {
            value: SemTense::RemotePast,
        },
        ("fTense", "vRecPst") => SemOp::Tense {
            value: SemTense::RecentPast,
        },
        ("fTense", "vHodPst") => SemOp::Tense {
            value: SemTense::HodiernalPast,
        },
        ("fTense", "vImmPst") => SemOp::Tense {
            value: SemTense::ImmediatePast,
        },
        ("fTense", "vCloseFut") => SemOp::Tense {
            value: SemTense::NearFuture,
        },
        ("fTense", "vRemFut") => SemOp::Tense {
            value: SemTense::RemoteFuture,
        },
        ("fTense", "vFutPerf") => SemOp::Tense {
            value: SemTense::FuturePerfect,
        },
        ("fTense", "vPstPerf") => SemOp::Tense {
            value: SemTense::PastPerfect,
        },
        ("fTense", "vRelPst") => SemOp::Tense {
            value: SemTense::RelativePast,
        },
        ("fTense", "vRelPres") => SemOp::Tense {
            value: SemTense::RelativePresent,
        },
        ("fTense", "vRelFut") => SemOp::Tense {
            value: SemTense::RelativeFuture,
        },
        ("fAspect", "vPerfv") => SemOp::Aspect {
            value: SemAspect::Perfective,
        },
        ("fAspect", "vImpfv") => SemOp::Aspect {
            value: SemAspect::Imperfective,
        },
        ("fAspect", "vProg") => SemOp::Aspect {
            value: SemAspect::Progressive,
        },
        ("fAspect", "vCont") => SemOp::Aspect {
            value: SemAspect::Continuous,
        },
        ("fAspect", "vHab") => SemOp::Aspect {
            value: SemAspect::Habitual,
        },
        ("fAspect", "vResultative") => SemOp::Aspect {
            value: SemAspect::Resultative,
        },
        ("fAspect", "vIter") => SemOp::Aspect {
            value: SemAspect::Iterative,
        },
        ("fAspect", "vFreq") => SemOp::Aspect {
            value: SemAspect::Frequentative,
        },
        ("fAspect", "vInchoa") => SemOp::Aspect {
            value: SemAspect::Inchoative,
        },
        ("fAspect", "vCess") => SemOp::Aspect {
            value: SemAspect::Cessative,
        },
        ("fAspect", "vDist") => SemOp::Aspect {
            value: SemAspect::Distributive,
        },
        ("fMood", "vIndic") => SemOp::Mood {
            value: SemMood::Indicative,
        },
        ("fMood", "vDecl") => SemOp::Mood {
            value: SemMood::Declarative,
        },
        ("fMood", "vImpv" | "vImmImpv") => SemOp::Mood {
            value: SemMood::Imperative,
        },
        ("fMood", "vSubjnct") => SemOp::Mood {
            value: SemMood::Subjunctive,
        },
        ("fMood", "vCond") => SemOp::Mood {
            value: SemMood::Conditional,
        },
        ("fMood", "vOpt") => SemOp::Mood {
            value: SemMood::Optative,
        },
        ("fMood", "vJuss") => SemOp::Mood {
            value: SemMood::Jussive,
        },
        ("fMood", "vInterog") => SemOp::Question,
        ("fMood", "vReal") => SemOp::Mood {
            value: SemMood::Realis,
        },
        ("fMood", "vIrrealis") => SemOp::Mood {
            value: SemMood::Irrealis,
        },
        ("fMood", "vPossbl") => SemOp::Mood {
            value: SemMood::Possibility,
        },
        ("fMood", "vOblig") => SemOp::Mood {
            value: SemMood::Obligation,
        },
        ("fMood", "vNec") => SemOp::Mood {
            value: SemMood::Necessity,
        },
        ("fMood", "vPermis") => SemOp::Mood {
            value: SemMood::Permission,
        },
        ("fMood", "vProhib") => SemOp::Mood {
            value: SemMood::Prohibitive,
        },
        ("fMood", "vVolit") => SemOp::Mood {
            value: SemMood::Volitive,
        },
        ("fMood", "vDubit") => SemOp::Mood {
            value: SemMood::Dubitative,
        },
        ("fMood", "vSpecu") => SemOp::Mood {
            value: SemMood::Speculative,
        },
        ("fMood", "vEvi") => SemOp::Mood {
            value: SemMood::Evidential,
        },
        ("fMood", "vQuot") => SemOp::Mood {
            value: SemMood::Quotative,
        },
        ("fMood", "vDeduct") => SemOp::Mood {
            value: SemMood::Deductive,
        },
        ("fMood", "vAssump") => SemOp::Mood {
            value: SemMood::Assumptive,
        },
        ("fMood", "vAudit") => SemOp::Mood {
            value: SemMood::Auditory,
        },
        ("fMood", "vVis") => SemOp::Mood {
            value: SemMood::Visual,
        },
        ("fMood", "vNonvis") => SemOp::Mood {
            value: SemMood::NonVisual,
        },
        ("fMood", "vSensor") => SemOp::Mood {
            value: SemMood::Sensory,
        },
        ("fPolarity", "vMinus") => SemOp::Negation,
        ("fPolarity", "vPlus") => SemOp::Affirmative,
        ("fVoice", "vAct") => SemOp::Voice {
            value: SemVoiceFocus::Actor,
        },
        ("fVoice", "vPass" | "vPersPass" | "vSynthPass") => SemOp::Voice {
            value: SemVoiceFocus::Passive,
        },
        ("fVoice", "vImpersPass") => SemOp::Voice {
            value: SemVoiceFocus::ImpersonalPassive,
        },
        ("fVoice", "vAntiPass") => SemOp::Voice {
            value: SemVoiceFocus::Antipassive,
        },
        ("fVoice", "vMid" | "vMedPass") => SemOp::Voice {
            value: SemVoiceFocus::Middle,
        },
        ("fFocus", "vAF") => SemOp::Voice {
            value: SemVoiceFocus::Actor,
        },
        ("fFocus", "vPF") => SemOp::Voice {
            value: SemVoiceFocus::Patient,
        },
        ("fFocus", "vGF") => SemOp::Voice {
            value: SemVoiceFocus::Goal,
        },
        ("fFocus", "vIF") => SemOp::Voice {
            value: SemVoiceFocus::Instrumental,
        },
        ("fSwitchRef", "vSameSubjMrkr") => SemOp::ClauseLink {
            value: SemClauseLink::Ss,
        },
        ("fSwitchRef", "vDiffSubjMrkr") => SemOp::ClauseLink {
            value: SemClauseLink::Ds,
        },
        ("fDeg", "vPositive") => SemOp::Degree {
            value: SemDegree::Positive,
        },
        ("fDeg", "vComp") => SemOp::Degree {
            value: SemDegree::Comparative,
        },
        ("fDeg", "vSup") => SemOp::Degree {
            value: SemDegree::Superlative,
        },
        ("fCase", "vNom") => SemOp::Case {
            value: SemCase::Nominative,
        },
        ("fCase", "vAcc") => SemOp::Case {
            value: SemCase::Accusative,
        },
        ("fCase", "vErg") => SemOp::Case {
            value: SemCase::Ergative,
        },
        ("fCase", "vAbs") => SemOp::Case {
            value: SemCase::Absolutive,
        },
        ("fCase", "vGen") => SemOp::Case {
            value: SemCase::Genitive,
        },
        ("fCase", "vDat") => SemOp::Case {
            value: SemCase::Dative,
        },
        ("fCase", "vLoc") if pos == Some(PosKind::Verb) => SemOp::Voice {
            value: SemVoiceFocus::Locative,
        },
        ("fCase", "vLoc") => SemOp::Case {
            value: SemCase::Locative,
        },
        ("fCase", "vAbl") => SemOp::Case {
            value: SemCase::Ablative,
        },
        ("fCase", "vAll") => SemOp::Case {
            value: SemCase::Allative,
        },
        ("fCase", "vInst") => SemOp::Case {
            value: SemCase::Instrumental,
        },
        ("fCase", "vComit") => SemOp::Case {
            value: SemCase::Comitative,
        },
        ("fCase", "vIll") => SemOp::Case {
            value: SemCase::Illative,
        },
        ("fCase", "vEss") => SemOp::Case {
            value: SemCase::Essive,
        },
        ("fCase", "vVoc") => SemOp::Case {
            value: SemCase::Vocative,
        },
        ("fCase", "vBen") => SemOp::Case {
            value: SemCase::Benefactive,
        },
        ("fCase", "vParti") => SemOp::Case {
            value: SemCase::Partitive,
        },
        ("fCase", "vIness") => SemOp::Case {
            value: SemCase::Inessive,
        },
        ("fCase", "vElat") => SemOp::Case {
            value: SemCase::Elative,
        },
        ("fCase", "vTranslat") => SemOp::Case {
            value: SemCase::Translative,
        },
        ("fCase", "vEqua") => SemOp::Case {
            value: SemCase::Equative,
        },
        ("fCase", "vAbess") => SemOp::Case {
            value: SemCase::Abessive,
        },
        ("fCase", "vObl") => SemOp::Case {
            value: SemCase::Oblique,
        },
        _ => return None,
    };
    Some(vec![op])
}

fn map_etic_value_only(val: &str, role: SemRole, pos: Option<PosKind>) -> Option<Vec<SemOp>> {
    let feat = match val {
        "v1" | "v1Ex" | "v1Incl" | "v2" | "v3" | "v3Prox" | "v3Obv" => "fPers",
        "vSg" | "vPl" | "vDual" | "vTrial" | "vPaucal" => "fNum",
        "vMasc" | "vFem" | "vNeut" => "fGender",
        "vAnim" | "vInanim" | "vHum" => "fClass",
        "vDefIdent" | "vDef" | "vIndef" | "vSpec" | "vNonSpec" => "fDefiniteness",
        "vPst" | "vPret" | "vPres" | "vFut" | "vNonPst" | "vNonFut" | "vRemPst" | "vRecPst"
        | "vHodPst" | "vImmPst" | "vCloseFut" | "vRemFut" | "vFutPerf" | "vPstPerf" | "vRelPst"
        | "vRelPres" | "vRelFut" => "fTense",
        "vPerfv" | "vImpfv" | "vProg" | "vCont" | "vHab" | "vResultative" | "vIter" | "vFreq"
        | "vInchoa" | "vCess" | "vDist" => "fAspect",
        "vIndic" | "vDecl" | "vImpv" | "vImmImpv" | "vSubjnct" | "vCond" | "vOpt" | "vJuss"
        | "vInterog" | "vReal" | "vIrrealis" | "vPossbl" | "vOblig" | "vNec" | "vPermis"
        | "vProhib" | "vVolit" | "vDubit" | "vSpecu" | "vEvi" | "vQuot" | "vDeduct" | "vAssump"
        | "vAudit" | "vVis" | "vNonvis" | "vSensor" => "fMood",
        "vMinus" | "vPlus" => "fPolarity",
        "vAct" | "vPass" | "vPersPass" | "vSynthPass" | "vImpersPass" | "vAntiPass" | "vMid"
        | "vMedPass" => "fVoice",
        "vAF" | "vPF" | "vGF" | "vIF" => "fFocus",
        "vSameSubjMrkr" | "vDiffSubjMrkr" => "fSwitchRef",
        "vPositive" | "vComp" | "vSup" => "fDeg",
        "vNom" | "vAcc" | "vErg" | "vAbs" | "vGen" | "vDat" | "vLoc" | "vAbl" | "vAll"
        | "vInst" | "vComit" | "vIll" | "vEss" | "vVoc" | "vBen" | "vParti" | "vIness"
        | "vElat" | "vTranslat" | "vEqua" | "vAbess" | "vObl" => "fCase",
        _ => return None,
    };
    map_etic_catalog(feat, val, role, pos)
}

fn num_op(role: SemRole, value: SemNumber) -> SemOp {
    if role == SemRole::Unspecified {
        SemOp::LooseNumber { value }
    } else {
        SemOp::Number { role, value }
    }
}

/// Lower-case words that are also English words, guarded when appearing alone or all-lowercase.
const ENGLISH_WORDS: [&str; 8] = ["all", "pass", "ins", "com", "abs", "cont", "comp", "perf"];

/// Parses a standard Leipzig / UniMorph / GOLD tag string (with `/` syncretism) into `SemOp` alternatives.
fn parse_std_label(gloss: &str, pos: Option<PosKind>, is_deriv: bool) -> Option<Vec<Vec<SemOp>>> {
    let trimmed = gloss.trim();
    if trimmed.is_empty() {
        return None;
    }
    // Standard Leipzig `/` syncretism produces multiple candidate alternatives.
    if trimmed.contains('/') {
        let mut alts = Vec::new();
        for branch in trimmed.split('/') {
            let b = branch.trim();
            if b.is_empty() {
                return None;
            }
            let branch_alts = parse_single_std_label(b, pos, is_deriv)?;
            alts.extend(branch_alts);
        }
        return (!alts.is_empty()).then_some(alts);
    }
    parse_single_std_label(trimmed, pos, is_deriv)
}

fn parse_single_std_label(
    gloss: &str,
    pos: Option<PosKind>,
    is_deriv: bool,
) -> Option<Vec<Vec<SemOp>>> {
    let parts: Vec<&str> = gloss
        .split(['.', '-', '_', ':', ' ', '+'])
        .filter(|p| !p.is_empty())
        .collect();
    if parts.is_empty() {
        return None;
    }
    let alone = parts.len() == 1;
    let mut ops: Vec<SemOp> = Vec::new();
    // Track adjacent role markers so `SBJ.1SG.OBJ.3PL` and `1SG.SBJ.3PL.OBJ` bind distinctly.
    let mut pending_role: Option<(SemRole, bool)> = None;
    let mut last_person_start: Option<usize> = None;
    let mut has_person = false;
    let mut has_number = false;
    let mut lone_class_letter = false;

    // Special case: verbal `LOC.PASS` -> symmetrical locative focus/voice.
    if pos == Some(PosKind::Verb)
        && parts.len() == 2
        && parts[0].eq_ignore_ascii_case("LOC")
        && parts[1].eq_ignore_ascii_case("PASS")
    {
        return Some(vec![vec![SemOp::Voice {
            value: SemVoiceFocus::Locative,
        }]]);
    }

    for &raw_part in &parts {
        let upper = raw_part.to_ascii_uppercase();
        let is_word = ENGLISH_WORDS
            .iter()
            .any(|w| raw_part.eq_ignore_ascii_case(w));
        let is_lower = raw_part == raw_part.to_ascii_lowercase();
        if raw_part != upper && (raw_part.len() == 1 || (is_word && (alone || is_lower))) {
            return None;
        }
        let token = upper.as_str();
        let role_tok = match token {
            "SBJ" | "SUBJ" if parts.len() > 1 => Some((SemRole::Who, false)),
            "S" | "A" if parts.len() > 1 => Some((SemRole::Who, true)),
            "OBJ" if parts.len() > 1 => Some((SemRole::Whom, false)),
            "O" | "P" if parts.len() > 1 => Some((SemRole::Whom, true)),
            "POSS" if pos != Some(PosKind::Verb) && parts.len() > 1 => {
                Some((SemRole::Owner, false))
            }
            "ERG" if parts.len() > 1 && last_person_start.is_some() => Some((SemRole::Erg, false)),
            "ABS" if parts.len() > 1 && last_person_start.is_some() => Some((SemRole::Abs, false)),
            _ => None,
        };
        if let Some((r, single_letter)) = role_tok {
            // Wait to see if a person follows; otherwise bind backwards to the unroled person.
            if let Some(start) = last_person_start {
                let has_unroled = ops[start..].iter().any(|op| {
                    matches!(
                        op,
                        SemOp::Person {
                            role: SemRole::Unspecified,
                            ..
                        }
                    )
                });
                if has_unroled && pending_role.is_none() {
                    apply_container_role(&mut ops[start..], r);
                    last_person_start = None;
                    continue;
                }
            }
            pending_role = Some((r, single_letter));
            continue;
        }
        let start = ops.len();
        let last_is_third = last_person_start.is_some_and(|p_start| {
            ops[p_start..].iter().any(|op| {
                matches!(
                    op,
                    SemOp::Person {
                        value: SemPerson::Third | SemPerson::ThirdProx | SemPerson::ThirdObv,
                        ..
                    }
                )
            })
        });
        let all_digits = !token.is_empty() && token.bytes().all(|b| b.is_ascii_digit());
        if all_digits && last_is_third {
            ops.push(SemOp::Concord {
                kind: SemConcord::NounClass,
            });
            continue;
        }
        let mut token_ops = match map_std_token(token, pos, is_deriv) {
            Some(list) => list,
            None if token.len() == 1 && token.bytes().all(|b| b.is_ascii_alphabetic()) => {
                lone_class_letter = true;
                vec![SemOp::Concord {
                    kind: SemConcord::NounClass,
                }]
            }
            None => return None,
        };
        let is_person = token_ops
            .iter()
            .any(|op| matches!(op, SemOp::Person { .. }));
        let is_number = token_ops
            .iter()
            .any(|op| matches!(op, SemOp::LooseNumber { .. } | SemOp::Number { .. }));
        has_person |= is_person;
        has_number |= is_number;
        let is_modifier = token_ops.iter().any(|op| {
            matches!(
                op,
                SemOp::LooseNumber { .. } | SemOp::LooseClusivity { .. } | SemOp::Gender { .. }
            )
        });
        if let Some((r, single_letter)) = pending_role {
            if is_person {
                apply_container_role(&mut token_ops, r);
                pending_role = None;
                last_person_start = Some(start);
            } else if is_modifier && !single_letter {
                apply_container_role(&mut token_ops, r);
            } else if single_letter {
                // Single role letter with no adjacent person acts as noun-class concord (`A.SG`).
                lone_class_letter = true;
                ops.push(SemOp::Concord {
                    kind: SemConcord::NounClass,
                });
                pending_role = None;
            }
        } else if is_person {
            last_person_start = Some(start);
        } else if is_modifier {
            if let Some(p_start) = last_person_start {
                if let Some(r) = ops[p_start..].iter().find_map(|op| match op {
                    SemOp::Person { role, .. } if *role != SemRole::Unspecified => Some(*role),
                    _ => None,
                }) {
                    apply_container_role(&mut token_ops, r);
                }
            }
        }
        ops.extend(token_ops);
    }

    if let Some((r, single_letter)) = pending_role {
        if let Some(start) = last_person_start {
            apply_container_role(&mut ops[start..], r);
        } else if single_letter {
            lone_class_letter = true;
            ops.push(SemOp::Concord {
                kind: SemConcord::NounClass,
            });
        } else {
            return None;
        }
    }
    if lone_class_letter && (has_person || !has_number) {
        return None;
    }

    if ops.is_empty() {
        return None;
    }
    dedup_preserve(&mut ops);
    Some(vec![ops])
}

/// Maps one normalized uppercase standard token to `Vec<SemOp>` by exact match only.
fn map_std_token(token: &str, pos: Option<PosKind>, is_deriv: bool) -> Option<Vec<SemOp>> {
    use SemAspect::*;
    use SemCase::*;
    use SemClauseLink::*;
    use SemClusivity::*;
    use SemDefiniteness::*;
    use SemDegree::*;
    use SemDerivOp::*;
    use SemGender::*;
    use SemMood::*;
    use SemNumber::*;
    use SemPerson::*;
    use SemTense::*;
    use SemVoiceFocus::*;

    let ops: Vec<SemOp> = match token {
        // Standalone person / number / gender / clusivity.
        "1" => vec![SemOp::Person {
            role: SemRole::Unspecified,
            value: First,
        }],
        "2" => vec![SemOp::Person {
            role: SemRole::Unspecified,
            value: Second,
        }],
        "3" => vec![SemOp::Person {
            role: SemRole::Unspecified,
            value: Third,
        }],
        "3PROX" => vec![SemOp::Person {
            role: SemRole::Unspecified,
            value: ThirdProx,
        }],
        "3OBV" => vec![SemOp::Person {
            role: SemRole::Unspecified,
            value: ThirdObv,
        }],
        "SG" => vec![SemOp::LooseNumber { value: Singular }],
        "PL" => vec![SemOp::LooseNumber { value: Plural }],
        "DU" => vec![SemOp::LooseNumber { value: Dual }],
        "TRIAL" => vec![SemOp::LooseNumber { value: Trial }],
        "PAUCAL" => vec![SemOp::LooseNumber { value: Paucal }],
        "M" => vec![SemOp::Gender {
            role: SemRole::Unspecified,
            value: Masculine,
        }],
        "F" => vec![SemOp::Gender {
            role: SemRole::Unspecified,
            value: Feminine,
        }],
        "N" => vec![SemOp::Gender {
            role: SemRole::Unspecified,
            value: Neuter,
        }],
        "ANIM" => vec![SemOp::Gender {
            role: SemRole::Unspecified,
            value: Animate,
        }],
        "INAN" | "INANIM" => vec![SemOp::Gender {
            role: SemRole::Unspecified,
            value: Inanimate,
        }],
        "HUM" => vec![SemOp::Gender {
            role: SemRole::Unspecified,
            value: Human,
        }],
        "INCL" => vec![SemOp::LooseClusivity { value: Inclusive }],
        "EXCL" => vec![SemOp::LooseClusivity { value: Exclusive }],

        // Exact fused person+number / possessor / mood+person bundles (no general DSL).
        "1SG" | "SG1" => person_num(SemRole::Unspecified, First, Singular),
        "2SG" | "SG2" => person_num(SemRole::Unspecified, Second, Singular),
        "3SG" | "SG3" => person_num(SemRole::Unspecified, Third, Singular),
        "1PL" | "PL1" => person_num(SemRole::Unspecified, First, Plural),
        "2PL" | "PL2" => person_num(SemRole::Unspecified, Second, Plural),
        "3PL" | "PL3" => person_num(SemRole::Unspecified, Third, Plural),
        "1DU" | "DU1" => person_num(SemRole::Unspecified, First, Dual),
        "2DU" | "DU2" => person_num(SemRole::Unspecified, Second, Dual),
        "3DU" | "DU3" => person_num(SemRole::Unspecified, Third, Dual),
        "1INCL" => vec![
            SemOp::Person {
                role: SemRole::Unspecified,
                value: First,
            },
            SemOp::LooseNumber { value: Plural },
            SemOp::LooseClusivity { value: Inclusive },
        ],
        "1EXCL" => vec![
            SemOp::Person {
                role: SemRole::Unspecified,
                value: First,
            },
            SemOp::LooseNumber { value: Plural },
            SemOp::LooseClusivity { value: Exclusive },
        ],
        "P1SG" | "PXSG1" => person_num(SemRole::Owner, First, Singular),
        "P2SG" | "PXSG2" => person_num(SemRole::Owner, Second, Singular),
        "P3SG" | "PXSG3" => person_num(SemRole::Owner, Third, Singular),
        "P1PL" | "PXPL1" => person_num(SemRole::Owner, First, Plural),
        "P2PL" | "PXPL2" => person_num(SemRole::Owner, Second, Plural),
        "P3PL" | "PXPL3" => person_num(SemRole::Owner, Third, Plural),
        "PXDU1" => person_num(SemRole::Owner, First, Dual),
        "PXDU2" => person_num(SemRole::Owner, Second, Dual),
        "PXDU3" => person_num(SemRole::Owner, Third, Dual),
        "IMP2SG" => vec![
            SemOp::Mood { value: Imperative },
            SemOp::Person {
                role: SemRole::Who,
                value: Second,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: Singular,
            },
        ],
        "IMP2PL" => vec![
            SemOp::Mood { value: Imperative },
            SemOp::Person {
                role: SemRole::Who,
                value: Second,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: Plural,
            },
        ],
        "IMP3SG" => vec![
            SemOp::Mood { value: Imperative },
            SemOp::Person {
                role: SemRole::Who,
                value: Third,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: Singular,
            },
        ],
        "IMP3PL" => vec![
            SemOp::Mood { value: Imperative },
            SemOp::Person {
                role: SemRole::Who,
                value: Third,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: Plural,
            },
        ],
        "OPT1SG" => vec![
            SemOp::Mood { value: Optative },
            SemOp::Person {
                role: SemRole::Who,
                value: First,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: Singular,
            },
        ],
        "OPT1PL" => vec![
            SemOp::Mood { value: Optative },
            SemOp::Person {
                role: SemRole::Who,
                value: First,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: Plural,
            },
        ],
        "OPT2SG" => vec![
            SemOp::Mood { value: Optative },
            SemOp::Person {
                role: SemRole::Who,
                value: Second,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: Singular,
            },
        ],
        "OPT2PL" => vec![
            SemOp::Mood { value: Optative },
            SemOp::Person {
                role: SemRole::Who,
                value: Second,
            },
            SemOp::Number {
                role: SemRole::Who,
                value: Plural,
            },
        ],
        "INDPRS" => vec![
            SemOp::Mood { value: Indicative },
            SemOp::Tense { value: Present },
        ],
        "INDPRT" => vec![
            SemOp::Mood { value: Indicative },
            SemOp::Tense { value: Preterite },
        ],
        "INDPRTCONNEG" => vec![
            SemOp::Mood { value: Indicative },
            SemOp::Tense { value: Preterite },
            SemOp::Mood { value: Connegative },
        ],
        "CONDPRS" => vec![
            SemOp::Mood { value: Conditional },
            SemOp::Tense { value: Present },
        ],
        "POTPRS" => vec![
            SemOp::Mood { value: Potential },
            SemOp::Tense { value: Present },
        ],
        "ACTIOLOC" => vec![
            SemOp::Deriv { value: ActionNmlz },
            SemOp::Case {
                value: SemCase::Locative,
            },
        ],
        "ACTIOGEN" => vec![
            SemOp::Deriv { value: ActionNmlz },
            SemOp::Case { value: Genitive },
        ],
        "ACTIONOM" => vec![
            SemOp::Deriv { value: ActionNmlz },
            SemOp::Case { value: Nominative },
        ],
        "ACTIOESS" => vec![
            SemOp::Deriv { value: ActionNmlz },
            SemOp::Case { value: Essive },
        ],

        // Tense.
        "PST" | "PAST" => vec![SemOp::Tense { value: Past }],
        "PRET" => vec![SemOp::Tense { value: Preterite }],
        "PRS" | "PRES" => vec![SemOp::Tense { value: Present }],
        "NPST" => vec![SemOp::Tense { value: NonPast }],
        "NFUT" => vec![SemOp::Tense { value: NonFuture }],
        "FUT" => vec![SemOp::Tense { value: Future }],

        // Aspect (including EticGlossList gaps: PRF, AOR, DUR, PUNC, STV).
        "PRF" | "PERF" => vec![SemOp::Aspect { value: Perfect }],
        "PROG" => vec![SemOp::Aspect { value: Progressive }],
        "IPFV" => vec![SemOp::Aspect {
            value: Imperfective,
        }],
        "CONT" => vec![SemOp::Aspect { value: Continuous }],
        "HAB" => vec![SemOp::Aspect { value: Habitual }],
        "PFV" => vec![SemOp::Aspect { value: Perfective }],
        "AOR" => vec![SemOp::Aspect { value: Aorist }],
        "DUR" => vec![SemOp::Aspect { value: Durative }],
        "PUNC" | "PUNCT" => vec![SemOp::Aspect { value: Punctual }],
        "STV" | "STAT" => vec![SemOp::Aspect {
            value: SemAspect::Stative,
        }],
        "RES" => vec![SemOp::Aspect { value: Resultative }],
        "ITER" => vec![SemOp::Aspect { value: Iterative }],
        "FREQ" => vec![SemOp::Aspect {
            value: Frequentative,
        }],
        "DISTR" => vec![SemOp::Aspect {
            value: Distributive,
        }],

        // Mood, modality, evidentiality (incl. ABIL/POT/CONNEG/NECES/EVID gaps).
        "IND" => vec![SemOp::Mood { value: Indicative }],
        "DECL" => vec![SemOp::Mood { value: Declarative }],
        "IMP" | "IMPV" | "IMPRT" => vec![SemOp::Mood { value: Imperative }],
        "SBJV" | "SJV" | "SUBJ" => vec![SemOp::Mood { value: Subjunctive }],
        "COND" => vec![SemOp::Mood { value: Conditional }],
        "OPT" => vec![SemOp::Mood { value: Optative }],
        "JUSS" => vec![SemOp::Mood { value: Jussive }],
        "REAL" => vec![SemOp::Mood { value: Realis }],
        "IRR" => vec![SemOp::Mood { value: Irrealis }],
        "ABIL" => vec![SemOp::Mood { value: Ability }],
        "POT" => vec![SemOp::Mood { value: Potential }],
        "POSS" if pos == Some(PosKind::Verb) => vec![SemOp::Mood { value: Possibility }],
        "POSS" => vec![SemOp::Case { value: Possessive }],
        "POSSBL" => vec![SemOp::Mood { value: Possibility }],
        "OBLIG" => vec![SemOp::Mood { value: Obligation }],
        "NEC" | "NECES" => vec![SemOp::Mood { value: Necessity }],
        "PERM" | "PERMIS" => vec![SemOp::Mood { value: Permission }],
        "PROH" | "PROHIB" => vec![SemOp::Mood { value: Prohibitive }],
        "VOLIT" => vec![SemOp::Mood { value: Volitive }],
        "DUB" | "DUBIT" => vec![SemOp::Mood { value: Dubitative }],
        "SPEC" | "SPECU" => vec![SemOp::Mood { value: Speculative }],
        "EVI" | "EVID" => vec![SemOp::Mood { value: Evidential }],
        "QUOT" => vec![SemOp::Mood { value: Quotative }],
        "REP" => vec![SemOp::Mood { value: Reportative }],
        "DEDUCT" | "DEDUC" => vec![SemOp::Mood { value: Deductive }],
        "ASSUMP" | "ASSUM" => vec![SemOp::Mood { value: Assumptive }],
        "AUDIT" => vec![SemOp::Mood { value: Auditory }],
        "VIS" => vec![SemOp::Mood { value: Visual }],
        "NVIS" | "NONVIS" => vec![SemOp::Mood { value: NonVisual }],
        "SENSOR" => vec![SemOp::Mood { value: Sensory }],
        "CONNEG" => vec![SemOp::Mood { value: Connegative }],

        // Polarity, question, inverse.
        "NEG" => vec![SemOp::Negation],
        "AFF" => vec![SemOp::Affirmative],
        "Q" | "INTEROG" => vec![SemOp::Question],
        "INV" => vec![SemOp::Inverse],

        // Voice / symmetrical focus (incl. EticGlossList gap LF!).
        "ACT" | "AF" => vec![SemOp::Voice { value: Actor }],
        "PF" => vec![SemOp::Voice { value: Patient }],
        "GF" => vec![SemOp::Voice { value: Goal }],
        "IF" => vec![SemOp::Voice {
            value: SemVoiceFocus::Instrumental,
        }],
        "LF" => vec![SemOp::Voice {
            value: SemVoiceFocus::Locative,
        }],
        "PASS" if is_deriv => vec![SemOp::Deriv { value: Pass }],
        "PASS" => vec![SemOp::Voice { value: Passive }],
        "IMPERSPASS" => vec![SemOp::Voice {
            value: ImpersonalPassive,
        }],
        "REFL" if is_deriv => vec![SemOp::Deriv { value: Refl }],
        "REFL" => vec![SemOp::Voice { value: Reflexive }],
        "RECP" | "RECIP" if is_deriv => vec![SemOp::Deriv { value: Recp }],
        "RECP" | "RECIP" => vec![SemOp::Voice { value: Reciprocal }],
        "ANTIP" => vec![SemOp::Voice { value: Antipassive }],
        "MID" => vec![SemOp::Voice { value: Middle }],

        // Definiteness.
        "DEF" | "DEFID" => vec![SemOp::Definiteness { value: Definite }],
        "INDF" | "INDEF" => vec![SemOp::Definiteness { value: Indefinite }],

        // Case (with verb-aware LOC).
        "LOC" if pos == Some(PosKind::Verb) => vec![SemOp::Voice {
            value: SemVoiceFocus::Locative,
        }],
        "LOC" => vec![SemOp::Case {
            value: SemCase::Locative,
        }],
        "NOM" => vec![SemOp::Case { value: Nominative }],
        "ACC" => vec![SemOp::Case { value: Accusative }],
        "ERG" => vec![SemOp::Case { value: Ergative }],
        "ABS" => vec![SemOp::Case { value: Absolutive }],
        "GEN" => vec![SemOp::Case { value: Genitive }],
        "DAT" => vec![SemOp::Case { value: Dative }],
        "ABL" => vec![SemOp::Case { value: Ablative }],
        "ALL" => vec![SemOp::Case { value: Allative }],
        "INS" | "INST" => vec![SemOp::Case {
            value: SemCase::Instrumental,
        }],
        "COM" => vec![SemOp::Case { value: Comitative }],
        "ILL" => vec![SemOp::Case { value: Illative }],
        "ESS" => vec![SemOp::Case { value: Essive }],
        "VOC" => vec![SemOp::Case { value: Vocative }],
        "BEN" => vec![SemOp::Case {
            value: SemCase::Benefactive,
        }],
        "PARTI" => vec![SemOp::Case { value: Partitive }],
        "INESS" => vec![SemOp::Case { value: Inessive }],
        "ELAT" => vec![SemOp::Case { value: Elative }],
        "TRANSLAT" => vec![SemOp::Case { value: Translative }],
        "EQUA" => vec![SemOp::Case { value: Equative }],
        "ABESS" => vec![SemOp::Case { value: Abessive }],
        "OBL" => vec![SemOp::Case { value: Oblique }],
        "ATTR" => vec![SemOp::Case { value: Attributive }],

        // Degree.
        "CMPR" | "CMPV" | "COMP" => vec![SemOp::Degree { value: Comparative }],
        "SUPL" | "SPRL" | "SUPERL" => vec![SemOp::Degree { value: Superlative }],

        // Clause links (incl. REL/CONV/GER/SS/DS/SEQ/SIM gaps).
        "REL" => vec![SemOp::ClauseLink { value: Rel }],
        "CONV" => vec![SemOp::ClauseLink { value: Conv }],
        "GER" => vec![SemOp::ClauseLink { value: Ger }],
        "SS" => vec![SemOp::ClauseLink { value: Ss }],
        "DS" => vec![SemOp::ClauseLink { value: Ds }],
        "SEQ" => vec![SemOp::ClauseLink { value: Seq }],
        "SIM" => vec![SemOp::ClauseLink { value: Sim }],

        // Derivational & non-finite (incl. CAUS/INF/PTCP/NMLZ/COP/REDUP/DEIC/DIM/AUG/ORD gaps).
        "CAUS" => vec![SemOp::Deriv { value: Caus }],
        "APPL" => vec![SemOp::Deriv { value: Appl }],
        "INF" => vec![SemOp::Deriv { value: Inf }],
        "PTCP" => vec![SemOp::Deriv { value: Ptcp }],
        "PRSPRC" => vec![SemOp::Deriv { value: PrsPtcp }],
        "PRFPRC" => vec![SemOp::Deriv { value: PstPtcp }],
        "NMLZ" => vec![SemOp::Deriv { value: Nmlz }],
        "NOMAG" => vec![SemOp::Deriv { value: AgentNmlz }],
        "NOMACT" | "ACTIO" => vec![SemOp::Deriv { value: ActionNmlz }],
        "VBLZ" => vec![SemOp::Deriv { value: Vblz }],
        "COP" => vec![SemOp::Deriv { value: Cop }],
        "RED" | "REDUP" => vec![SemOp::Deriv { value: Redup }],
        "PLUR" => vec![SemOp::Deriv {
            value: Pluractional,
        }],
        "DIM" => vec![SemOp::Deriv { value: Dim }],
        "AUG" => vec![SemOp::Deriv { value: Aug }],
        "ORD" => vec![SemOp::Deriv { value: Ord }],
        "DEIC" => vec![SemOp::Deriv { value: Deic }],
        "HON" => vec![SemOp::Deriv { value: Hon }],
        _ => return None,
    };
    Some(ops)
}

fn person_num(role: SemRole, person: SemPerson, number: SemNumber) -> Vec<SemOp> {
    vec![
        SemOp::Person {
            role,
            value: person,
        },
        num_op(role, number),
    ]
}

#[cfg(test)]
mod tests;
