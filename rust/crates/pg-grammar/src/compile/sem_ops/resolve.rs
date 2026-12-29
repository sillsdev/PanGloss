//! Per-MSA `SemOp` resolution precedence: FieldWorks catalog -> project overrides -> standard table.

use pg_grammar_model::sem_op::{
    CompiledMsaSemantics, SemCompileWarning, SemOp, SemOpSource, SemWarningCode,
};
use pg_snapshot::Msa;

use super::fw_features::{extract_fs_ops, ContainerKind, FeatureIndex};
use super::std_tags::parse_std_label;
use super::{dedup_preserve, has_dimension, LabelOverrideMap, PosKind};

#[allow(clippy::too_many_arguments)]
pub(super) fn resolve_one_msa(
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
            ContainerKind::Role(pg_grammar_model::sem_op::SemRole::Unspecified),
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

    let gloss_clean = gloss.map(str::trim).filter(|s| !s.is_empty());

    // 2. Optional flat compile-time override table (exact whole label -> Vec<Vec<SemOp>>).
    let override_match =
        gloss_clean.and_then(|g| overrides.get(g).filter(|a| !a.is_empty()).cloned());

    // 3. Shipped POS-aware GOLD / UniMorph / Leipzig fallback table on gloss.
    let std_alts = if override_match.is_some() {
        None
    } else {
        gloss_clean.and_then(|g| parse_std_label(g, pos, is_deriv))
    };

    if had_fw_semantic {
        let extra = override_match.as_ref().or(std_alts.as_ref());
        if let Some(alts) = extra {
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
            let mut combined = Vec::new();
            for alt in alts {
                let mut merged = fw_ops.clone();
                for op in alt {
                    if !has_dimension(&merged, *op) {
                        merged.push(*op);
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

    if let Some(alts) = override_match {
        let g = gloss_clean.unwrap_or_default();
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
            alternatives: alts,
            source: SemOpSource::OverrideMap,
            ambiguous,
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
