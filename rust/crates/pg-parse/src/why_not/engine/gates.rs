//! Stem-name, bound-root, syntactic-feature, MPR-feature, and obligatory-feature failure classifiers for `why-not`.

use pg_featstruct::{FeatId, FeatureStruct, FeatureValue};
use pg_grammar_model::model::mpr_group::mpr_match_grouped_observed;
use pg_grammar_model::model::{
    AllomorphOwner, MRuleId, MorphRuleDef, MorphemeId, MprSet, RootAllomorphDef, StemNameId,
};
use pg_rules::word::{MorphRecord, RuntimeRoot, NO_APPLICATION};

use super::*;

type RootAllomorphOwner<'a> = (MorphemeId, Option<(&'a [RootAllomorphDef], usize)>);

impl Searcher<'_> {
    /// A `stem_name` answer for `BoundRoot`, `RequiredStemName`, or `ExcludedStemName`.
    pub(super) fn stem_name_failure(
        &self,
        word: &Word,
        node: &TraceNode,
        pins: &[Pin],
        root_index: usize,
    ) -> Option<FirstFailure> {
        let reason = node.failure_reason?;
        let hc_reason = format!("{reason:?}");
        let allomorph = node.failed_allomorph.or(word.root_allomorph).or_else(|| {
            let root_m = pins.get(root_index)?.morpheme;
            self.morpher
                .allomorphs_in_morph_order(word)
                .into_iter()
                .find(|r| r.morpheme == root_m)
                .map(|r| r.allomorph)
        });

        // A `RequiredStemName` emitted during synthesis names the rule rather than a root allomorph.
        if reason == FailureReason::RequiredStemName
            && node.failed_allomorph.is_none()
            && matches!(node.source, TraceSource::MorphRule(_))
        {
            if let TraceSource::MorphRule(rule) = node.source {
                if let Some(failure) = self.rule_required_stem_name_failure(rule, pins, &hc_reason)
                {
                    return Some(failure);
                }
            }
        }

        let allomorph = allomorph?;
        let record = word
            .morphs
            .iter()
            .find(|r| r.allomorph == allomorph)
            .or_else(|| {
                word.morphs
                    .iter()
                    .find(|r| Some(r.allomorph) == word.root_allomorph)
            });
        let (morpheme, root_info) = self.resolve_root_owner(allomorph, record)?;
        let position = self
            .position_of_allomorph(allomorph, pins, word)
            .or(Some(root_index));
        let morph = self.morph_ref(morpheme, Some(allomorph))?;

        match reason {
            FailureReason::BoundRoot => {
                let label = self.label_with(morpheme, Some(allomorph));
                Some(FirstFailure {
                    kind: FailureKind::StemName,
                    plain: format!("{label} is a bound root and cannot appear alone"),
                    position,
                    hc_reason: Some(hc_reason),
                    provenance: Provenance::HcReported,
                    object: Some(FailureObject {
                        kind: ObjectType::Allomorph,
                        id: self.g.allomorph_xml_key(allomorph).map(str::to_string),
                        guid: self.form_guid(allomorph),
                        name: None,
                    }),
                    morphs: vec![morph],
                    members: Vec::new(),
                    environments: Vec::new(),
                    context: None,
                    environment: None,
                    stem_name: None,
                    features: Vec::new(),
                    alternatives: None,
                    gate: None,
                    slot: None,
                })
            }
            FailureReason::RequiredStemName => {
                let (allos, idx) = root_info?;
                let sn = allos.get(idx)?.stem_name?;
                let sn_def = self.g.stem_names.get(sn.0 as usize)?;
                let label = self.label_with(morpheme, Some(allomorph));
                Some(FirstFailure {
                    kind: FailureKind::StemName,
                    plain: format!(
                        "{label} requires stem name {}, which the word's features do not satisfy",
                        sn_def.xml_id
                    ),
                    position,
                    hc_reason: Some(hc_reason),
                    provenance: Provenance::HcReported,
                    object: Some(FailureObject {
                        kind: ObjectType::StemName,
                        id: Some(sn_def.xml_id.clone()),
                        guid: None,
                        name: sn_def.name.clone(),
                    }),
                    morphs: vec![morph],
                    members: Vec::new(),
                    environments: Vec::new(),
                    context: None,
                    environment: None,
                    stem_name: Some(sn_def.xml_id.clone()),
                    features: Vec::new(),
                    alternatives: None,
                    gate: None,
                    slot: None,
                })
            }
            FailureReason::ExcludedStemName => {
                let (allos, idx) = root_info?;
                let fs = self.stem_name_scope_fs(word, record);
                let sn = self.excluding_stem_name(allos, idx, fs)?;
                let sn_def = self.g.stem_names.get(sn.0 as usize)?;
                let label = self.label_with(morpheme, Some(allomorph));
                Some(FirstFailure {
                    kind: FailureKind::StemName,
                    plain: format!("{label} is excluded by stem name {}", sn_def.xml_id),
                    position,
                    hc_reason: Some(hc_reason),
                    provenance: Provenance::HcReported,
                    object: Some(FailureObject {
                        kind: ObjectType::StemName,
                        id: Some(sn_def.xml_id.clone()),
                        guid: None,
                        name: sn_def.name.clone(),
                    }),
                    morphs: vec![morph],
                    members: Vec::new(),
                    environments: Vec::new(),
                    context: None,
                    environment: None,
                    stem_name: Some(sn_def.xml_id.clone()),
                    features: Vec::new(),
                    alternatives: None,
                    gate: None,
                    slot: None,
                })
            }
            _ => None,
        }
    }

    /// A rule-level gate emitted during synthesis (`output: None`, `input: Some(word)`) for the pinned derivation.
    pub(super) fn synthesis_gate_failure(
        &self,
        n: &TraceNode,
        pins: &[Pin],
        root_index: usize,
    ) -> Option<FirstFailure> {
        if n.output.is_some() {
            return None;
        }
        let reason = n.failure_reason?;
        if !matches!(
            reason,
            FailureReason::RequiredStemName
                | FailureReason::RequiredSyntacticFeatureStruct
                | FailureReason::RequiredMprFeatures
                | FailureReason::ExcludedMprFeatures
        ) {
            return None;
        }
        let input = n.input.as_ref()?;
        if !self.is_pinned_derivation(input, pins, root_index) {
            return None;
        }
        let TraceSource::MorphRule(rule) = n.source else {
            return None;
        };
        let rule_morpheme = self.morpheme_of_rule(rule)?;
        let pin = pins.iter().find(|p| p.morpheme == rule_morpheme)?;
        if let Some(sub) = n.subrule_index.and_then(|s| usize::try_from(s).ok()) {
            if let Some(allo) = self
                .g
                .mrules
                .get(rule.0 as usize)
                .and_then(MorphRuleDef::affix_allomorphs)
                .and_then(|allos| allos.get(sub))
            {
                if !pin.allows_allomorph(allo.id) {
                    return None;
                }
            }
        }
        match reason {
            FailureReason::RequiredStemName => {
                self.rule_required_stem_name_failure(rule, pins, "RequiredStemName")
            }
            FailureReason::RequiredSyntacticFeatureStruct => {
                self.rule_syn_feature_clash_failure(rule, input, pins)
            }
            FailureReason::RequiredMprFeatures | FailureReason::ExcludedMprFeatures => {
                self.mpr_feature_clash_failure(input, reason, n.failure_context.as_ref(), pins)
            }
            _ => None,
        }
    }

    /// A `feature_clash` answer for a synthesis-time rule-level `RequiredSyntacticFeatureStruct` failure.
    fn rule_syn_feature_clash_failure(
        &self,
        rule: MRuleId,
        input: &Word,
        pins: &[Pin],
    ) -> Option<FirstFailure> {
        let required_id = match self.g.mrules.get(rule.0 as usize)? {
            MorphRuleDef::AffixProcess(def) => def.required_syn_fs,
            MorphRuleDef::Realizational(def) => def.required_syn_fs,
            MorphRuleDef::Compounding(_) => return None,
        };
        let required = self.g.fs_interner.get(required_id);
        let mut features = Vec::new();
        self.feature_clashes(required, &input.syn_fs, "", &mut features);
        let first = features.first()?.clone();
        let (morph, failure_object, position, label) =
            self.describe_trace_object(TraceObject::MorphRule(rule), input, pins)?;
        let plain = format!(
            "{label} requires {}={}, but the word has {}",
            first.path, first.required, first.actual
        );
        Some(FirstFailure {
            kind: FailureKind::FeatureClash,
            plain,
            position,
            hc_reason: Some("RequiredSyntacticFeatureStruct".to_string()),
            provenance: Provenance::HcReported,
            object: failure_object,
            morphs: vec![morph],
            members: Vec::new(),
            environments: Vec::new(),
            context: None,
            environment: None,
            stem_name: None,
            features,
            alternatives: None,
            gate: None,
            slot: None,
        })
    }

    fn rule_required_stem_name_failure(
        &self,
        rule: MRuleId,
        pins: &[Pin],
        hc_reason: &str,
    ) -> Option<FirstFailure> {
        let sn = match self.g.mrules.get(rule.0 as usize)? {
            MorphRuleDef::AffixProcess(def) => def.required_stem_name?,
            _ => return None,
        };
        let sn_def = self.g.stem_names.get(sn.0 as usize)?;
        let rule_morpheme = self.morpheme_of_rule(rule)?;
        let position = pins.iter().position(|p| p.morpheme == rule_morpheme);
        let single_allo = position.and_then(|pos| pins[pos].single_allomorph());
        Some(FirstFailure {
            kind: FailureKind::StemName,
            plain: format!(
                "{} requires stem name {}, which the stem does not carry",
                self.label(rule_morpheme),
                sn_def.xml_id
            ),
            position,
            hc_reason: Some(hc_reason.to_string()),
            provenance: Provenance::HcReported,
            object: Some(FailureObject {
                kind: ObjectType::StemName,
                id: Some(sn_def.xml_id.clone()),
                guid: None,
                name: sn_def.name.clone(),
            }),
            morphs: vec![self.morph_ref(rule_morpheme, single_allo)?],
            members: Vec::new(),
            environments: Vec::new(),
            context: None,
            environment: None,
            stem_name: Some(sn_def.xml_id.clone()),
            features: Vec::new(),
            alternatives: None,
            gate: None,
            slot: None,
        })
    }

    fn resolve_root_owner(
        &self,
        allomorph: AllomorphId,
        record: Option<&MorphRecord>,
    ) -> Option<RootAllomorphOwner<'_>> {
        if let Some(RuntimeRoot::Guessed(gr)) = record.and_then(|r| r.runtime_root.as_deref()) {
            let entry = self.g.entries.get(gr.pattern_entry.0 as usize)?;
            let idx = entry
                .allomorphs
                .iter()
                .position(|a| a.id == gr.pattern_allo);
            return Some((
                entry.morpheme,
                idx.map(|i| (entry.allomorphs.as_slice(), i)),
            ));
        }
        match *self.g.allomorph_owners.get(allomorph.0 as usize)? {
            AllomorphOwner::Root(le, idx) => {
                let entry = self.g.entries.get(le.0 as usize)?;
                Some((
                    entry.morpheme,
                    Some((entry.allomorphs.as_slice(), idx as usize)),
                ))
            }
            AllomorphOwner::Affix(_, _) => None,
        }
    }

    fn stem_name_scope_fs<'w>(
        &self,
        word: &'w Word,
        record: Option<&MorphRecord>,
    ) -> &'w FeatureStruct {
        if let Some(m) = record {
            if m.application != 0 && m.application != NO_APPLICATION {
                if let Some(nh) = word.non_heads().iter().find(|nh| {
                    nh.morphs
                        .iter()
                        .any(|r| r.application == m.application && r.allomorph == m.allomorph)
                }) {
                    return &nh.syn_fs;
                }
            }
        }
        &word.syn_fs
    }

    fn excluding_stem_name(
        &self,
        allos: &[RootAllomorphDef],
        idx: usize,
        fs: &FeatureStruct,
    ) -> Option<StemNameId> {
        let exempt: &[pg_featstruct::FsId] = match allos.get(idx)?.stem_name {
            Some(other) => &self.g.stem_names.get(other.0 as usize)?.regions,
            None => &[],
        };
        allos
            .iter()
            .enumerate()
            .filter(|&(i, _)| i != idx)
            .filter_map(|(_, other)| other.stem_name)
            .find(|&sn| {
                self.g.stem_names.get(sn.0 as usize).is_some_and(|def| {
                    def.regions
                        .iter()
                        .filter(|r| !exempt.contains(r))
                        .any(|&r| pg_featstruct::subsumes(self.g.fs_interner.get(r), fs))
                })
            })
    }

    /// A `feature_clash` answer for `RequiredSyntacticFeatureStruct`.
    pub(super) fn syn_feature_clash_failure(
        &self,
        word: &Word,
        context: Option<&FailureContext>,
        pins: &[Pin],
    ) -> Option<FirstFailure> {
        let Some(RejectionEvidence::SyntacticFeatures {
            object,
            required,
            actual,
        }) = context?.evidence.as_ref()
        else {
            return None;
        };
        let mut features = Vec::new();
        self.feature_clashes(required, actual, "", &mut features);
        let first = features.first()?.clone();
        let (morph, failure_object, position, label) =
            self.describe_trace_object(*object, word, pins)?;
        let plain = format!(
            "{label} requires {}={}, but the word has {}",
            first.path, first.required, first.actual
        );
        Some(FirstFailure {
            kind: FailureKind::FeatureClash,
            plain,
            position,
            hc_reason: Some("RequiredSyntacticFeatureStruct".to_string()),
            provenance: Provenance::HcReported,
            object: failure_object,
            morphs: vec![morph],
            members: Vec::new(),
            environments: Vec::new(),
            context: None,
            environment: None,
            stem_name: None,
            features,
            alternatives: None,
            gate: None,
            slot: None,
        })
    }

    /// A `feature_clash` answer for `RequiredMprFeatures` or `ExcludedMprFeatures`.
    pub(super) fn mpr_feature_clash_failure(
        &self,
        word: &Word,
        reason: FailureReason,
        context: Option<&FailureContext>,
        pins: &[Pin],
    ) -> Option<FirstFailure> {
        let Some(RejectionEvidence::MprFeatures {
            object,
            required,
            excluded,
            actual,
        }) = context?.evidence.as_ref()
        else {
            return None;
        };
        let is_excluded = reason == FailureReason::ExcludedMprFeatures;
        let tested = if is_excluded { excluded } else { required };
        let features = self.mpr_feature_diffs(tested, actual, is_excluded);
        let first = features.first()?.clone();
        let (morph, failure_object, position, label) =
            self.describe_trace_object(*object, word, pins)?;
        let plain = if is_excluded {
            format!(
                "{label} excludes MPR feature {}, which the word carries",
                first.path
            )
        } else {
            format!(
                "{label} requires MPR feature {}, which the word lacks",
                first.path
            )
        };
        Some(FirstFailure {
            kind: FailureKind::FeatureClash,
            plain,
            position,
            hc_reason: Some(format!("{reason:?}")),
            provenance: Provenance::HcReported,
            object: failure_object,
            morphs: vec![morph],
            members: Vec::new(),
            environments: Vec::new(),
            context: None,
            environment: None,
            stem_name: None,
            features,
            alternatives: None,
            gate: None,
            slot: None,
        })
    }

    fn mpr_feature_diffs(
        &self,
        tested: &MprSet,
        actual: &MprSet,
        excluded: bool,
    ) -> Vec<FeatureDiff> {
        let mut diffs = Vec::new();
        let (want, have) = if excluded {
            ("absent", "present")
        } else {
            ("present", "absent")
        };
        mpr_match_grouped_observed(
            &self.g.mpr_groups,
            tested,
            actual,
            excluded,
            |_group, _bucket, blocked| {
                for id in blocked.iter() {
                    let path = self
                        .g
                        .mpr_features
                        .get(id.0 as usize)
                        .map(|f| format!("mpr/{}", f.xml_id))
                        .unwrap_or_else(|| format!("mpr/{}", id.0));
                    diffs.push(FeatureDiff {
                        path,
                        required: want.to_string(),
                        actual: have.to_string(),
                    });
                }
            },
        );
        diffs
    }

    /// A `feature_clash` answer for `ObligatorySyntacticFeatures`.
    pub(super) fn obligatory_features_failure(&self, word: &Word) -> Option<FirstFailure> {
        let features: Vec<FeatureDiff> = word
            .obligatory
            .iter()
            .filter(|&&f| !contains_feature(&word.syn_fs, f))
            .map(|&f| FeatureDiff {
                path: self.syn_feature_name(f),
                required: "(present)".to_string(),
                actual: "(unspecified)".to_string(),
            })
            .collect();
        let first = features.first()?.clone();
        Some(FirstFailure {
            kind: FailureKind::FeatureClash,
            plain: format!(
                "obligatory feature {} is unspecified on the word",
                first.path
            ),
            position: None,
            hc_reason: Some("ObligatorySyntacticFeatures".to_string()),
            provenance: Provenance::HcReported,
            object: None,
            morphs: Vec::new(),
            members: Vec::new(),
            environments: Vec::new(),
            context: None,
            environment: None,
            stem_name: None,
            features,
            alternatives: None,
            gate: None,
            slot: None,
        })
    }

    fn describe_trace_object(
        &self,
        object: TraceObject,
        word: &Word,
        pins: &[Pin],
    ) -> Option<(MorphRef, Option<FailureObject>, Option<usize>, String)> {
        match object {
            TraceObject::Allomorph(a) => {
                let morpheme = self.morpheme_of_allomorph(a)?;
                let morph = self.morph_ref(morpheme, Some(a))?;
                let failure_object = Some(FailureObject {
                    kind: ObjectType::Allomorph,
                    id: self.g.allomorph_xml_key(a).map(str::to_string),
                    guid: self.form_guid(a),
                    name: None,
                });
                let position = self
                    .position_of_allomorph(a, pins, word)
                    .or_else(|| pins.iter().position(|p| p.morpheme == morpheme));
                let label = self.label_with(morpheme, Some(a));
                Some((morph, failure_object, position, label))
            }
            TraceObject::MorphRule(r) => {
                let morpheme = self.morpheme_of_rule(r)?;
                let position = pins.iter().position(|p| p.morpheme == morpheme);
                let single_allo = position.and_then(|pos| pins[pos].single_allomorph());
                let morph = self.morph_ref(morpheme, single_allo)?;
                let failure_object = Some(FailureObject {
                    kind: ObjectType::Rule,
                    id: Some(self.morpheme_name(morpheme)?),
                    guid: super::super::morpheme_guid(self.g, morpheme).and_then(|g| g.msa_guid),
                    name: None,
                });
                let label = self.label(morpheme);
                Some((morph, failure_object, position, label))
            }
            TraceObject::Morpheme(m) => {
                let morph = self.morph_ref(m, None)?;
                let label = self.label(m);
                Some((morph, None, None, label))
            }
        }
    }

    /// The path segment name of a syntactic feature: `"head"`/`"foot"` for the synthetic wrapper features, else `xml_id`.
    pub(super) fn syn_feature_name(&self, feat: FeatId) -> String {
        let system = &self.g.syn_features;
        if system.head == Some(feat) {
            "head".to_string()
        } else if system.foot == Some(feat) {
            "foot".to_string()
        } else {
            system
                .features
                .get(feat.0 as usize)
                .map(|f| f.xml_id.clone())
                .unwrap_or_else(|| feat.0.to_string())
        }
    }
}

fn contains_feature(fs: &FeatureStruct, feat: FeatId) -> bool {
    if fs.get(feat).is_some() {
        return true;
    }
    fs.entries().iter().any(|(_, v)| match v {
        FeatureValue::Complex(inner) => contains_feature(inner, feat),
        FeatureValue::Symbolic(_) => false,
    })
}

#[cfg(test)]
mod tests {
    use super::super::test_support::*;
    use super::*;
    use pg_featstruct::{FeatureStructBuilder, SymbolBits};
    use pg_grammar_model::model::MprId;
    use pg_rules::trace::TraceSink;
    use pg_rules::word::MorphRecord;
    use std::sync::Arc;

    fn failed_with_ctx(
        sink: &TreeTraceSink,
        w: &Word,
        reason: FailureReason,
        allomorph: Option<AllomorphId>,
        ctx: Option<FailureContext>,
    ) -> TraceNode {
        let root = sink.analyze_word(w);
        let h = sink.failed(root, w, reason);
        if let Some(a) = allomorph {
            sink.set_failed_allomorph(h, a);
        }
        if let Some(c) = ctx {
            sink.set_failure_context(h, c);
        }
        sink.node(h)
    }

    fn stem_name_xml() -> &'static str {
        r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>WhyNotGates</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
    <HeadFeatures>
      <SymbolicFeature id="featPers"><Name>pers</Name>
        <Symbols><Symbol id="symP1">1</Symbol><Symbol id="symP2">2</Symbol></Symbols>
      </SymbolicFeature>
      <SymbolicFeature id="featNum"><Name>num</Name>
        <Symbols><Symbol id="symSg">sg</Symbol><Symbol id="symPl">pl</Symbol></Symbols>
      </SymbolicFeature>
    </HeadFeatures>
    <MorphologicalPhonologicalRuleFeatures>
      <MorphologicalPhonologicalRuleFeature id="mprA">A</MorphologicalPhonologicalRuleFeature>
    </MorphologicalPhonologicalRuleFeatures>
    <StemNames>
      <StemName id="snP1" partsOfSpeech="posV">
        <Name>P1</Name>
        <Regions>
          <Region><AssignedHeadFeatures><FeatureValue feature="featPers" symbolValues="symP1"/></AssignedHeadFeatures></Region>
        </Regions>
      </StemName>
    </StemNames>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="mrSuf">
        <Name>S</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrSuf" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>suf</Name>
            <MorphemeId>SUF</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subSuf">
                <MorphologicalInput>
                  <PhoneticSequence id="stem"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny"/></OptionalSegmentSequence></PhoneticSequence>
                </MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="stem"/><InsertSegments><PhoneticShape>m</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eRoot" partOfSpeech="posV">
            <Allomorphs>
              <Allomorph id="aDefault"><PhoneticShape>tam</PhoneticShape></Allomorph>
              <Allomorph id="aRestricted" stemName="snP1"><PhoneticShape>kap</PhoneticShape></Allomorph>
            </Allomorphs>
            <MorphemeId>ROOT</MorphemeId>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#
    }

    fn gates_rig() -> (
        Arc<Grammar>,
        Morpher,
        AllomorphId,
        AllomorphId,
        AllomorphId,
        Vec<Pin>,
    ) {
        let g = Arc::new(pg_grammar::load(stem_name_xml()).unwrap());
        let e = &g.entries[entry(&g, "eRoot")];
        let a_def = e.allomorphs[0].id;
        let a_res = e.allomorphs[1].id;
        let suf = rule_allomorph(&g, "mrSuf");
        let pins = vec![
            Pin {
                morpheme: e.morpheme,
                allomorphs: Vec::new(),
            },
            Pin {
                morpheme: rule_morpheme(&g, "mrSuf"),
                allomorphs: Vec::new(),
            },
        ];
        let morpher = Morpher::new(g.clone(), 1_000_000);
        (g, morpher, a_def, a_res, suf, pins)
    }

    fn head_fs(g: &Grammar, feat_id: &str, sym_idx: u32) -> FeatureStruct {
        let head = g.syn_features.head.unwrap();
        let feat = FeatId(
            g.syn_features
                .features
                .iter()
                .position(|f| f.xml_id == feat_id)
                .unwrap() as u16,
        );
        let mut inner = FeatureStructBuilder::with_capacity(1);
        inner.add(feat, FeatureValue::Symbolic(SymbolBits::single(sym_idx)));
        let mut outer = FeatureStructBuilder::with_capacity(2);
        outer.add(
            g.syn_features.pos,
            FeatureValue::Symbolic(SymbolBits::single(0)),
        );
        outer.add(head, FeatureValue::Complex(inner.build()));
        outer.build()
    }

    #[test]
    fn stem_name_reasons_classify_with_schema_fields() {
        let (g, morpher, a_def, a_res, _suf, pins) = gates_rig();
        let searcher = Searcher::new(&g, &morpher);
        let sink = TreeTraceSink::with_failure_context();
        let root_m = pins[0].morpheme;

        let mut w_res = word();
        w_res.root_allomorph = Some(a_res);
        w_res.morphs.push(MorphRecord::new(a_res, root_m, 0));

        let bound_node =
            failed_with_ctx(&sink, &w_res, FailureReason::BoundRoot, Some(a_res), None);
        let WhyNotOutcome::Rejected(bound) =
            searcher.classify("kap", &bound_node, &pins[..1], 0, 0)
        else {
            panic!("expected BoundRoot rejection")
        };
        assert_eq!(bound.kind, FailureKind::StemName);
        assert_eq!(bound.hc_reason.as_deref(), Some("BoundRoot"));
        assert_eq!(bound.stem_name, None);
        assert_eq!(bound.morphs[0].allomorph.as_deref(), Some("aRestricted"));

        let req_node = failed_with_ctx(
            &sink,
            &w_res,
            FailureReason::RequiredStemName,
            Some(a_res),
            None,
        );
        let WhyNotOutcome::Rejected(req) = searcher.classify("kap", &req_node, &pins[..1], 0, 0)
        else {
            panic!("expected RequiredStemName rejection")
        };
        assert_eq!(req.kind, FailureKind::StemName);
        assert_eq!(req.hc_reason.as_deref(), Some("RequiredStemName"));
        assert_eq!(req.stem_name.as_deref(), Some("snP1"));
        assert_eq!(req.morphs[0].allomorph.as_deref(), Some("aRestricted"));

        let mut w_def = word();
        w_def.root_allomorph = Some(a_def);
        w_def.syn_fs = head_fs(&g, "featPers", 0);
        w_def.morphs.push(MorphRecord::new(a_def, root_m, 0));

        let excl_node = failed_with_ctx(
            &sink,
            &w_def,
            FailureReason::ExcludedStemName,
            Some(a_def),
            None,
        );
        let WhyNotOutcome::Rejected(excl) = searcher.classify("tam", &excl_node, &pins[..1], 0, 0)
        else {
            panic!("expected ExcludedStemName rejection")
        };
        assert_eq!(excl.kind, FailureKind::StemName);
        assert_eq!(excl.hc_reason.as_deref(), Some("ExcludedStemName"));
        assert_eq!(excl.stem_name.as_deref(), Some("snP1"));
        assert_eq!(excl.morphs[0].allomorph.as_deref(), Some("aDefault"));
    }

    #[test]
    fn feature_clash_reasons_classify_with_schema_fields() {
        let (g, morpher, a_def, _a_res, suf, pins) = gates_rig();
        let searcher = Searcher::new(&g, &morpher);
        let sink = TreeTraceSink::with_failure_context();

        let mut w = word();
        w.root_allomorph = Some(a_def);
        w.morphs.push(MorphRecord::new(a_def, pins[0].morpheme, 0));
        w.morphs.push(MorphRecord::new(suf, pins[1].morpheme, 1));

        // RequiredSyntacticFeatureStruct with unspecified actual value
        let syn_node = failed_with_ctx(
            &sink,
            &w,
            FailureReason::RequiredSyntacticFeatureStruct,
            Some(suf),
            Some(FailureContext {
                evidence: Some(RejectionEvidence::SyntacticFeatures {
                    object: TraceObject::Allomorph(suf),
                    required: head_fs(&g, "featNum", 1),
                    actual: FeatureStruct::EMPTY,
                }),
                ..Default::default()
            }),
        );
        let WhyNotOutcome::Rejected(syn_f) = searcher.classify("tamm", &syn_node, &pins, 0, 0)
        else {
            panic!("expected RequiredSyntacticFeatureStruct rejection")
        };
        assert_eq!(syn_f.kind, FailureKind::FeatureClash);
        assert_eq!(
            syn_f.hc_reason.as_deref(),
            Some("RequiredSyntacticFeatureStruct")
        );
        let num_diff = syn_f
            .features
            .iter()
            .find(|d| d.path == "head/featNum")
            .unwrap_or_else(|| panic!("expected head/featNum diff in {:?}", syn_f.features));
        assert_eq!(num_diff.required, "symPl");
        assert_eq!(num_diff.actual, "(unspecified)");

        // RequiredMprFeatures
        let mut mpr_a = MprSet::EMPTY;
        mpr_a.insert(MprId(0));
        let req_mpr = failed_with_ctx(
            &sink,
            &w,
            FailureReason::RequiredMprFeatures,
            Some(suf),
            Some(FailureContext {
                evidence: Some(RejectionEvidence::MprFeatures {
                    object: TraceObject::Allomorph(suf),
                    required: mpr_a.clone(),
                    excluded: MprSet::EMPTY,
                    actual: MprSet::EMPTY,
                }),
                ..Default::default()
            }),
        );
        let WhyNotOutcome::Rejected(req_mpr_f) = searcher.classify("tamm", &req_mpr, &pins, 0, 0)
        else {
            panic!("expected RequiredMprFeatures rejection")
        };
        assert_eq!(req_mpr_f.kind, FailureKind::FeatureClash);
        assert_eq!(req_mpr_f.hc_reason.as_deref(), Some("RequiredMprFeatures"));
        assert_eq!(req_mpr_f.features[0].path, "mpr/mprA");
        assert_eq!(req_mpr_f.features[0].required, "present");
        assert_eq!(req_mpr_f.features[0].actual, "absent");

        // ExcludedMprFeatures
        let excl_mpr = failed_with_ctx(
            &sink,
            &w,
            FailureReason::ExcludedMprFeatures,
            Some(suf),
            Some(FailureContext {
                evidence: Some(RejectionEvidence::MprFeatures {
                    object: TraceObject::Allomorph(suf),
                    required: MprSet::EMPTY,
                    excluded: mpr_a.clone(),
                    actual: mpr_a,
                }),
                ..Default::default()
            }),
        );
        let WhyNotOutcome::Rejected(excl_mpr_f) = searcher.classify("tamm", &excl_mpr, &pins, 0, 0)
        else {
            panic!("expected ExcludedMprFeatures rejection")
        };
        assert_eq!(excl_mpr_f.kind, FailureKind::FeatureClash);
        assert_eq!(excl_mpr_f.hc_reason.as_deref(), Some("ExcludedMprFeatures"));
        assert_eq!(excl_mpr_f.features[0].path, "mpr/mprA");
        assert_eq!(excl_mpr_f.features[0].required, "absent");
        assert_eq!(excl_mpr_f.features[0].actual, "present");

        // ObligatorySyntacticFeatures
        let num_feat = FeatId(
            g.syn_features
                .features
                .iter()
                .position(|f| f.xml_id == "featNum")
                .unwrap() as u16,
        );
        let mut w_obl = w.clone();
        w_obl.obligatory.push(num_feat);
        let obl_node = failed_with_ctx(
            &sink,
            &w_obl,
            FailureReason::ObligatorySyntacticFeatures,
            None,
            None,
        );
        let WhyNotOutcome::Rejected(obl_f) = searcher.classify("tamm", &obl_node, &pins, 0, 0)
        else {
            panic!("expected ObligatorySyntacticFeatures rejection")
        };
        assert_eq!(obl_f.kind, FailureKind::FeatureClash);
        assert_eq!(
            obl_f.hc_reason.as_deref(),
            Some("ObligatorySyntacticFeatures")
        );
        assert_eq!(obl_f.features[0].path, "featNum");
        assert_eq!(obl_f.features[0].actual, "(unspecified)");
    }

    #[test]
    fn stem_name_is_answered() {
        assert!(FailureKind::StemName.is_answered());
        assert!(FailureKind::answered().contains(&"stem_name".to_string()));
    }

    #[test]
    fn progress_ranks_feature_clash_by_position() {
        let clash = |position| FirstFailure {
            kind: FailureKind::FeatureClash,
            plain: String::new(),
            position,
            hc_reason: Some("RequiredSyntacticFeatureStruct".to_string()),
            provenance: Provenance::HcReported,
            object: None,
            morphs: Vec::new(),
            members: Vec::new(),
            environments: Vec::new(),
            context: None,
            environment: None,
            stem_name: None,
            features: Vec::new(),
            alternatives: None,
            gate: None,
            slot: None,
        };
        assert!(Progress::of_failure(&clash(Some(2))) > Progress::of_failure(&clash(Some(1))));
        assert!(Progress::of_failure(&clash(Some(0))) > Progress::of_failure(&clash(None)));
    }

    #[test]
    fn real_parse_classifies_bound_root_stem_names_and_synthesis_rule_gates() {
        use crate::why_not::{why_not, Candidate, ExpectedMorph, WhyNotRequest};

        let xml = r#"<?xml version="1.0" encoding="utf-8"?>
<HermitCrabInput>
  <Language>
    <Name>WhyNotRealGates</Name>
    <PartsOfSpeech><PartOfSpeech id="posV"><Name>V</Name></PartOfSpeech></PartsOfSpeech>
    <HeadFeatures>
      <SymbolicFeature id="featPers"><Name>pers</Name>
        <Symbols><Symbol id="symP1">1</Symbol><Symbol id="symP2">2</Symbol></Symbols>
      </SymbolicFeature>
      <SymbolicFeature id="featNum"><Name>num</Name>
        <Symbols><Symbol id="symSg">sg</Symbol><Symbol id="symPl">pl</Symbol></Symbols>
      </SymbolicFeature>
    </HeadFeatures>
    <MorphologicalPhonologicalRuleFeatures>
      <MorphologicalPhonologicalRuleFeature id="mprReq">Req</MorphologicalPhonologicalRuleFeature>
      <MorphologicalPhonologicalRuleFeature id="mprExcl">Excl</MorphologicalPhonologicalRuleFeature>
    </MorphologicalPhonologicalRuleFeatures>
    <StemNames>
      <StemName id="snP1" partsOfSpeech="posV">
        <Name>P1</Name>
        <Regions>
          <Region><AssignedHeadFeatures><FeatureValue feature="featPers" symbolValues="symP1"/></AssignedHeadFeatures></Region>
        </Regions>
      </StemName>
    </StemNames>
    <CharacterDefinitionTable id="t1">
      <Name>Main</Name>
      <SegmentDefinitions>
        <SegmentDefinition id="cT"><Representations><Representation>t</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cA"><Representations><Representation>a</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cM"><Representations><Representation>m</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cK"><Representations><Representation>k</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cP"><Representations><Representation>p</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cB"><Representations><Representation>b</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cE"><Representations><Representation>e</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cR"><Representations><Representation>r</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cN"><Representations><Representation>n</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cS"><Representations><Representation>s</Representation></Representations></SegmentDefinition>
        <SegmentDefinition id="cO"><Representations><Representation>o</Representation></Representations></SegmentDefinition>
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="ncAny"><Name>Any</Name></FeatureNaturalClass></NaturalClasses>
    <Strata>
      <Stratum characterDefinitionTable="t1" morphologicalRuleOrder="unordered" morphologicalRules="mrPers1 mrRuleSn mrMprReq mrMprExcl mrRealSyn">
        <Name>S</Name>
        <MorphologicalRuleDefinitions>
          <MorphologicalRule id="mrPers1" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>pers1</Name><MorphemeId>PERS1</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subPers1">
                <MorphologicalInput><PhoneticSequence id="s1"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="s1"/><InsertSegments><PhoneticShape>om</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <OutputHeadFeatures><FeatureValue feature="featPers" symbolValues="symP1"/></OutputHeadFeatures>
          </MorphologicalRule>
          <MorphologicalRule id="mrRuleSn" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV" requiredStemName="snP1">
            <Name>ruleSn</Name><MorphemeId>RULESN</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subRuleSn">
                <MorphologicalInput><PhoneticSequence id="s2"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="s2"/><InsertSegments><PhoneticShape>ek</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrMprReq" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>mprReq</Name><MorphemeId>MPRREQ</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subMprReq">
                <MorphologicalInput requiredMPRFeatures="mprReq"><PhoneticSequence id="s3"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="s3"/><InsertSegments><PhoneticShape>er</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <MorphologicalRule id="mrMprExcl" requiredPartsOfSpeech="posV" outputPartOfSpeech="posV">
            <Name>mprExcl</Name><MorphemeId>MPREXCL</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subMprExcl">
                <MorphologicalInput excludedMPRFeatures="mprExcl"><PhoneticSequence id="s4"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="s4"/><InsertSegments><PhoneticShape>en</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
          </MorphologicalRule>
          <RealizationalRule id="mrRealSyn">
            <Name>realSyn</Name><MorphemeId>REALSYN</MorphemeId>
            <MorphologicalSubrules>
              <MorphologicalSubrule id="subRealSyn">
                <MorphologicalInput><PhoneticSequence id="s5"><OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="ncAny"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>
                <MorphologicalOutput><CopyFromInput index="s5"/><InsertSegments><PhoneticShape>es</PhoneticShape></InsertSegments></MorphologicalOutput>
              </MorphologicalSubrule>
            </MorphologicalSubrules>
            <RealizationalFeatures><FeatureValue feature="featPers" symbolValues="symP1"/></RealizationalFeatures>
            <RequiredHeadFeatures><FeatureValue feature="featNum" symbolValues="symSg"/></RequiredHeadFeatures>
          </RealizationalRule>
        </MorphologicalRuleDefinitions>
        <LexicalEntries>
          <LexicalEntry id="eRoot" partOfSpeech="posV" ruleFeatures="mprExcl">
            <Allomorphs>
              <Allomorph id="aDefault"><PhoneticShape>tam</PhoneticShape></Allomorph>
              <Allomorph id="aRestricted" stemName="snP1"><PhoneticShape>kap</PhoneticShape></Allomorph>
            </Allomorphs>
            <MorphemeId>ROOT</MorphemeId>
          </LexicalEntry>
          <LexicalEntry id="eBound" partOfSpeech="posV">
            <Allomorphs>
              <Allomorph id="aBound" isBound="true"><PhoneticShape>ben</PhoneticShape></Allomorph>
            </Allomorphs>
            <MorphemeId>BOUND</MorphemeId>
          </LexicalEntry>
          <LexicalEntry id="ePl" partOfSpeech="posV">
            <Allomorphs><Allomorph id="aPl"><PhoneticShape>top</PhoneticShape></Allomorph></Allomorphs>
            <AssignedHeadFeatures><FeatureValue feature="featNum" symbolValues="symPl"/></AssignedHeadFeatures>
            <MorphemeId>PLROOT</MorphemeId>
          </LexicalEntry>
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>"#;
        let g = Arc::new(pg_grammar::load(xml).unwrap());
        let morpher = Morpher::new(g, 1_000_000);
        let run = |word: &str, specs: &[(&str, Option<&str>)]| {
            let positions = specs
                .iter()
                .map(|(m, a)| {
                    vec![ExpectedMorph {
                        morpheme: (*m).to_string(),
                        allomorph: a.map(str::to_string),
                        guid: None,
                    }]
                })
                .collect();
            let report = why_not(
                &morpher,
                &WhyNotRequest {
                    word,
                    candidates: vec![Candidate { positions }],
                    root_index: None,
                },
            )
            .unwrap();
            let WhyNotOutcome::Rejected(f) = report.results[0].outcome.clone() else {
                panic!(
                    "expected rejection for {word}: {:?}",
                    report.results[0].outcome
                )
            };
            *f
        };

        let bound = run("ben", &[("eBound", Some("aBound"))]);
        assert_eq!(bound.kind, FailureKind::StemName);
        assert_eq!(bound.hc_reason.as_deref(), Some("BoundRoot"));

        let req_sn = run("kap", &[("eRoot", Some("aRestricted"))]);
        assert_eq!(req_sn.kind, FailureKind::StemName);
        assert_eq!(req_sn.hc_reason.as_deref(), Some("RequiredStemName"));
        assert_eq!(req_sn.stem_name.as_deref(), Some("snP1"));

        let excl_sn = run(
            "tamom",
            &[("eRoot", Some("aDefault")), ("mrPers1", Some("subPers1"))],
        );
        assert_eq!(excl_sn.kind, FailureKind::StemName);
        assert_eq!(excl_sn.hc_reason.as_deref(), Some("ExcludedStemName"));
        assert_eq!(excl_sn.stem_name.as_deref(), Some("snP1"));

        let rule_sn = run(
            "tamek",
            &[("eRoot", Some("aDefault")), ("mrRuleSn", Some("subRuleSn"))],
        );
        assert_eq!(rule_sn.kind, FailureKind::StemName);
        assert_eq!(rule_sn.hc_reason.as_deref(), Some("RequiredStemName"));
        assert_eq!(rule_sn.stem_name.as_deref(), Some("snP1"));
        assert_eq!(rule_sn.position, Some(1));

        let mpr_req = run(
            "tamer",
            &[("eRoot", Some("aDefault")), ("mrMprReq", Some("subMprReq"))],
        );
        assert_eq!(mpr_req.kind, FailureKind::FeatureClash);
        assert_eq!(mpr_req.hc_reason.as_deref(), Some("RequiredMprFeatures"));
        assert_eq!(mpr_req.features[0].path, "mpr/mprReq");
        assert_eq!(mpr_req.position, Some(1));

        let mpr_excl = run(
            "tamen",
            &[
                ("eRoot", Some("aDefault")),
                ("mrMprExcl", Some("subMprExcl")),
            ],
        );
        assert_eq!(mpr_excl.kind, FailureKind::FeatureClash);
        assert_eq!(mpr_excl.hc_reason.as_deref(), Some("ExcludedMprFeatures"));
        assert_eq!(mpr_excl.features[0].path, "mpr/mprExcl");
        assert_eq!(mpr_excl.position, Some(1));

        let real_syn = run(
            "topes",
            &[("ePl", Some("aPl")), ("mrRealSyn", Some("subRealSyn"))],
        );
        assert_eq!(real_syn.kind, FailureKind::FeatureClash);
        assert_eq!(
            real_syn.hc_reason.as_deref(),
            Some("RequiredSyntacticFeatureStruct")
        );
        assert!(real_syn.features.iter().any(|d| d.path == "head/featNum"));
    }
}
