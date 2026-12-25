//! `batch --analyses --analysis-facts`: each reading's word-level part of speech and features after derivation, and its root's class.

use pg_featstruct::FeatureStruct;
use pg_grammar::model::Grammar;
use pg_lexicon::{
    identity_class_id, resolve_features, AuthoredRef, CanonicalFeature, CanonicalFeatureValue,
    SignatureId,
};
use pg_parse::parse_morph::ProjectedMorphs;
use pg_parse::WordAnalysis;
use serde::Serialize;

/// What the grammar knows about a morpheme, built once per run from the grammar alone.
pub(crate) struct AnalysisFacts<'g> {
    grammar: &'g Grammar,
    /// Per morpheme ordinal, for a root (a morph taken from the stem lexicon): its identity class id, `None` when the entry names no single part of speech.
    root_classes: Vec<Option<Option<SignatureId>>>,
}

impl<'g> AnalysisFacts<'g> {
    pub(crate) fn new(grammar: &'g Grammar) -> Self {
        let mut root_classes = vec![None; grammar.morphemes.len()];
        for entry in &grammar.entries {
            root_classes[entry.morpheme.0 as usize]
                .get_or_insert_with(|| identity_class_id(grammar, entry));
        }
        Self {
            grammar,
            root_classes,
        }
    }

    pub(crate) fn render(&self, analysis: &WordAnalysis, projected: &ProjectedMorphs) -> Facts {
        let guessed = analysis.guessed_pattern.map(|pattern| pattern.morpheme_id);
        let morphs = projected
            .analysis
            .morphs
            .iter()
            .zip(&projected.morphemes)
            .map(|(morph, &morpheme)| {
                if let Some(entry_id) = morph.supplied_entry.as_deref() {
                    let class = analysis
                        .morpheme_roots
                        .iter()
                        .flatten()
                        .chain(analysis.supplied_root.iter())
                        .find(|root| root.entry_id == entry_id)
                        .and_then(|root| root.realization_id.rsplit_once(':'))
                        .and_then(|(_, sig)| SignatureId::parse(sig).ok())
                        .map(|sig| sig.as_str().to_string());
                    let class_absent = class.is_none().then_some(ClassAbsent::NoPartOfSpeech);
                    return MorphFacts {
                        role: Role::Root,
                        class: Some(class),
                        class_absent,
                    };
                }
                self.morph(morph.guessed_string.is_some(), guessed, morpheme)
            })
            .collect();
        Facts {
            pos: analysis
                .pos_id
                .and_then(|id| self.final_pos(id))
                .map(Ref::from),
            features: self.pairs(&analysis.syn_fs),
            morphs,
        }
    }

    fn final_pos(&self, ordinal: u32) -> Option<AuthoredRef> {
        match &self.grammar.syn_features.features[self.grammar.syn_features.pos.0 as usize].kind {
            pg_grammar::model::SynFeatureKind::Symbolic { symbols, .. } => symbols
                .get(ordinal as usize)
                .map(|(id, label)| AuthoredRef {
                    id: id.clone(),
                    label: label.clone(),
                }),
            _ => None,
        }
    }

    fn morph(&self, is_guess: bool, guessed: Option<u32>, morpheme: u32) -> MorphFacts {
        let morpheme = if is_guess {
            guessed.unwrap_or(morpheme)
        } else {
            morpheme
        };
        let Some(root) = self
            .root_classes
            .get(morpheme as usize)
            .and_then(Option::as_ref)
        else {
            return MorphFacts {
                role: Role::Affix,
                class: None,
                class_absent: None,
            };
        };
        let (class, class_absent) = match root {
            _ if is_guess => (None, Some(ClassAbsent::Guessed)),
            Some(id) => (Some(id.as_str().to_string()), None),
            None => (None, Some(ClassAbsent::NoPartOfSpeech)),
        };
        MorphFacts {
            role: Role::Root,
            class: Some(class),
            class_absent,
        }
    }

    /// The feature structure as flat `feature=value` pairs, the part of speech left out; a nested feature's id and label are its path joined by `/`.
    fn pairs(&self, fs: &FeatureStruct) -> Vec<Pair> {
        let mut out = Vec::new();
        if let Ok(features) = resolve_features(self.grammar, fs) {
            let pos = &self.grammar.syn_features.features[self.grammar.syn_features.pos.0 as usize]
                .xml_id;
            flatten(&features, pos, &mut Vec::new(), &mut Vec::new(), &mut out);
        }
        out.sort_by(|a, b| (&a.feature, &a.value).cmp(&(&b.feature, &b.value)));
        out
    }
}

/// The id of the grammar's synthetic head-feature container.
const HEAD: &str = "__head__";

fn flatten(
    features: &[CanonicalFeature],
    pos: &str,
    ids: &mut Vec<String>,
    labels: &mut Vec<String>,
    out: &mut Vec<Pair>,
) {
    for feature in features {
        if ids.is_empty() && feature.feature.id == pos {
            continue;
        }
        // The head container is the word's own features: it is not part of any feature's path. A foot container keeps its id, so a foot feature never reads as a head one.
        if ids.is_empty() && feature.feature.id == HEAD {
            if let CanonicalFeatureValue::Complex(nested) = &feature.value {
                flatten(nested, pos, ids, labels, out);
            }
            continue;
        }
        ids.push(feature.feature.id.clone());
        labels.push(feature.feature.label.clone());
        match &feature.value {
            CanonicalFeatureValue::Symbolic(values) => {
                for value in values {
                    out.push(Pair {
                        feature: ids.join("/"),
                        feature_label: labels.join("/"),
                        value: value.id.clone(),
                        value_label: value.label.clone(),
                    });
                }
            }
            CanonicalFeatureValue::Complex(nested) => flatten(nested, pos, ids, labels, out),
        }
        ids.pop();
        labels.pop();
    }
}

/// The `facts` member of one reading.
#[derive(Serialize)]
pub(crate) struct Facts {
    /// The word's part of speech after every derivation; `null` when the analysis names none.
    pos: Option<Ref>,
    /// The word's morphosyntactic features, the part of speech left out.
    features: Vec<Pair>,
    /// One per element of the reading's `morphs`, in order.
    morphs: Vec<MorphFacts>,
}

#[derive(Serialize)]
struct Ref {
    id: String,
    label: String,
}

impl From<AuthoredRef> for Ref {
    fn from(r: AuthoredRef) -> Self {
        Self {
            id: r.id,
            label: r.label,
        }
    }
}

#[derive(Serialize)]
struct Pair {
    feature: String,
    #[serde(rename = "featureLabel")]
    feature_label: String,
    value: String,
    #[serde(rename = "valueLabel")]
    value_label: String,
}

#[derive(Serialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum Role {
    Root,
    Affix,
}

#[derive(Serialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
enum ClassAbsent {
    /// A root fabricated from a lexical pattern has no catalog class.
    Guessed,
    /// The root's entry names no single part of speech.
    NoPartOfSpeech,
}

#[derive(Serialize)]
struct MorphFacts {
    role: Role,
    /// A root: its class id, listed in `inventory.stemClasses` or `rootClasses`; `null` with `classAbsent` when it has none. Absent on an affix.
    #[serde(skip_serializing_if = "Option::is_none")]
    class: Option<Option<String>>,
    #[serde(rename = "classAbsent", skip_serializing_if = "Option::is_none")]
    class_absent: Option<ClassAbsent>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_foot_feature_keeps_its_container_and_a_head_feature_does_not() {
        let xml = r#"<HermitCrabInput><Language><Name>T</Name><PartsOfSpeech><PartOfSpeech id="p"><Name>p</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="s"><Representations><Representation>a</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><HeadFeatures><ComplexFeature id="agr"><Name>agr</Name></ComplexFeature><SymbolicFeature id="num"><Name>num</Name><Symbols><Symbol id="pl">pl</Symbol></Symbols></SymbolicFeature></HeadFeatures><FootFeatures><SymbolicFeature id="wh"><Name>wh</Name><Symbols><Symbol id="yes">yes</Symbol></Symbols></SymbolicFeature></FootFeatures><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries><LexicalEntry id="e" partOfSpeech="p"><Allomorphs><Allomorph id="x"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs><AssignedHeadFeatures><FeatureValue feature="agr"><FeatureValue feature="num" symbolValues="pl" /></FeatureValue></AssignedHeadFeatures><AssignedFootFeatures><FeatureValue feature="wh" symbolValues="yes" /></AssignedFootFeatures></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;
        let grammar = pg_grammar::load(xml).unwrap();
        let facts = AnalysisFacts::new(&grammar);
        let pairs = facts.pairs(grammar.fs_interner.get(grammar.entries[0].syn_fs));
        let paths: Vec<(&str, &str)> = pairs
            .iter()
            .map(|p| (p.feature.as_str(), p.value.as_str()))
            .collect();
        assert_eq!(paths, [("__foot__/wh", "yes"), ("agr/num", "pl")]);
    }

    #[test]
    fn each_value_is_a_pair_and_pairs_are_sorted_by_feature_then_value() {
        let xml = r#"<HermitCrabInput><Language><Name>T</Name><PartsOfSpeech><PartOfSpeech id="p"><Name>p</Name></PartOfSpeech></PartsOfSpeech><CharacterDefinitionTable id="t"><Name>T</Name><SegmentDefinitions><SegmentDefinition id="s"><Representations><Representation>a</Representation></Representations></SegmentDefinition></SegmentDefinitions></CharacterDefinitionTable><HeadFeatures><SymbolicFeature id="Num"><Name>num</Name><Symbols><Symbol id="sg">sg</Symbol><Symbol id="pl">pl</Symbol></Symbols></SymbolicFeature></HeadFeatures><FootFeatures><SymbolicFeature id="wh"><Name>wh</Name><Symbols><Symbol id="yes">yes</Symbol></Symbols></SymbolicFeature></FootFeatures><Strata><Stratum characterDefinitionTable="t"><Name>S</Name><LexicalEntries><LexicalEntry id="e" partOfSpeech="p"><Allomorphs><Allomorph id="x"><PhoneticShape>a</PhoneticShape></Allomorph></Allomorphs><AssignedHeadFeatures><FeatureValue feature="Num" symbolValues="sg pl" /></AssignedHeadFeatures><AssignedFootFeatures><FeatureValue feature="wh" symbolValues="yes" /></AssignedFootFeatures></LexicalEntry></LexicalEntries></Stratum></Strata></Language></HermitCrabInput>"#;
        let grammar = pg_grammar::load(xml).unwrap();
        let facts = AnalysisFacts::new(&grammar);
        let pairs = facts.pairs(grammar.fs_interner.get(grammar.entries[0].syn_fs));
        let paths: Vec<(&str, &str)> = pairs
            .iter()
            .map(|p| (p.feature.as_str(), p.value.as_str()))
            .collect();
        // The foot container comes first in the grammar's order and after `Num` once sorted.
        assert_eq!(
            paths,
            [("Num", "pl"), ("Num", "sg"), ("__foot__/wh", "yes")]
        );
    }
}
