//! FieldWorks `CatalogSourceId` and `FsFeatStruc` extraction into `SemOp`s.

use std::collections::BTreeMap;

use pg_grammar_model::sem_op::{
    SemAspect, SemCase, SemClauseLink, SemClusivity, SemCompileWarning, SemConcord,
    SemDefiniteness, SemDegree, SemGender, SemMood, SemNumber, SemOp, SemPerson, SemRole, SemTense,
    SemVoiceFocus, SemWarningCode,
};
use pg_snapshot::{
    ClosedFeature, ComplexFeature, FeatureStructure, FeatureStructureType, FeatureValueKind,
    FeatureValueSymbol,
};

use super::std_tags::parse_std_label;
use super::{apply_container_role, PosKind};

pub(super) struct FeatureIndex<'a> {
    closed: BTreeMap<&'a str, &'a ClosedFeature>,
    values: BTreeMap<&'a str, (&'a ClosedFeature, &'a FeatureValueSymbol)>,
    complex: BTreeMap<&'a str, &'a ComplexFeature>,
    types: BTreeMap<&'a str, &'a FeatureStructureType>,
}

impl<'a> FeatureIndex<'a> {
    pub(super) fn new(fs: &'a pg_snapshot::FeatureSystem) -> Self {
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
pub(super) enum ContainerKind {
    Role(SemRole),
    Concord,
}

#[allow(clippy::too_many_arguments)]
pub(super) fn extract_fs_ops(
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

pub(super) fn num_op(role: SemRole, value: SemNumber) -> SemOp {
    if role == SemRole::Unspecified {
        SemOp::LooseNumber { value }
    } else {
        SemOp::Number { role, value }
    }
}
