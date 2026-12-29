//! The stable grammar-health diagnostic codes, their wire strings, levels and owned advice.

use super::import_catalog::{DiagnosticAdvice, FieldWorksPlace};
use super::subject::GrammarHealthSubject;
use pg_snapshot::{DiagnosticLevel, ImportWarningCode};

/// The stable diagnostic codes this module reports (C# `GrammarHealthCodes`). Treat
/// [`GrammarHealthCode::wire`], not [`GrammarHealthDiagnostic::message`](crate::grammar_health::diagnostic::GrammarHealthDiagnostic::message), as the identifier a host
/// filters/suppresses/tests on -- the message text is free to change. Serializes as the bare wire
/// string.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub enum GrammarHealthCode {
    UndeclaredSegment,
    DuplicateFeatureBundle,
    StemWithoutCategory,
    InflectionalAffixWithoutTemplateSlot,
    UnclassifiedAffix,
    PartialReasonUnspecified,
    ProvisionalPhonemeFeatures,
    StoredAnalysisNoLongerParses,
    StoredAnalysisIncomplete,
    StoredAnalysisBudgetReached,
    StoredAnalysisExtraReading,
    ShadowedAlternate,
    LooseDeletion,
    DeletionTailFilter,
    FstPatternRootShape,
    FstCircumfixNoRoute,
    FstReduplicationNoRoute,
    FstProcessNotEmittable,
    FstShapeNotInSurfaceTable,
    ImportWarning(String),
}

impl GrammarHealthCode {
    /// Every grammar-health code in the stable contract.
    pub const ALL: &'static [Self] = &[
        Self::UndeclaredSegment,
        Self::DuplicateFeatureBundle,
        Self::StemWithoutCategory,
        Self::InflectionalAffixWithoutTemplateSlot,
        Self::UnclassifiedAffix,
        Self::PartialReasonUnspecified,
        Self::ProvisionalPhonemeFeatures,
        Self::StoredAnalysisNoLongerParses,
        Self::StoredAnalysisIncomplete,
        Self::StoredAnalysisBudgetReached,
        Self::StoredAnalysisExtraReading,
        Self::ShadowedAlternate,
        Self::LooseDeletion,
        Self::DeletionTailFilter,
        Self::FstPatternRootShape,
        Self::FstCircumfixNoRoute,
        Self::FstReduplicationNoRoute,
        Self::FstProcessNotEmittable,
        Self::FstShapeNotInSurfaceTable,
    ];

    /// The stable wire string for this diagnostic code.
    pub fn wire(&self) -> &str {
        match self {
            Self::UndeclaredSegment => "hc-undeclared-segment",
            Self::DuplicateFeatureBundle => "hc-duplicate-feature-bundle",
            Self::StemWithoutCategory => "hc-stem-no-grammatical-category",
            Self::InflectionalAffixWithoutTemplateSlot => {
                "hc-inflectional-affix-missing-template-slot"
            }
            Self::UnclassifiedAffix => "hc-unclassified-affix",
            Self::PartialReasonUnspecified => "hc-partial-reason-unspecified",
            Self::ProvisionalPhonemeFeatures => "provisional.phoneme-features",
            Self::StoredAnalysisNoLongerParses => "grammar.stored-analysis.no-longer-parses",
            Self::StoredAnalysisIncomplete => "grammar.stored-analysis.incomplete",
            Self::StoredAnalysisBudgetReached => "grammar.stored-analysis.budget-reached",
            Self::StoredAnalysisExtraReading => "grammar.stored-analysis.extra-reading",
            Self::ShadowedAlternate => "grammar.allomorph.shadowed",
            Self::LooseDeletion => "grammar.rule.loose-deletion",
            Self::DeletionTailFilter => "grammar.rule.deletion-tail-filter",
            Self::FstPatternRootShape => "fst.pattern-root-shape",
            Self::FstCircumfixNoRoute => "fst.circumfix-no-route",
            Self::FstReduplicationNoRoute => "fst.reduplication-no-route",
            Self::FstProcessNotEmittable => "fst.process-not-emittable",
            Self::FstShapeNotInSurfaceTable => "fst.shape-not-in-surface-table",
            Self::ImportWarning(code) => code,
        }
    }

    /// Why a construct retained in the converted Grammar blocks FST publication.
    pub fn fst_reason(&self) -> Option<&'static str> {
        match self {
            Self::UndeclaredSegment => Some("The loaded allomorph or rule retains a segment absent from the declared inventory; the FST cannot emit its alphabet symbol."),
            Self::StemWithoutCategory => Some("The stem is retained as a partial entry with unenforced category restrictions; FST support for partial morphemes is unproven."),
            Self::InflectionalAffixWithoutTemplateSlot => Some("The affix is retained as a partial rule with incomplete template restrictions; FST support for partial morphemes is unproven."),
            Self::UnclassifiedAffix => Some("The unclassified affix is retained as a partial rule; FST support for partial morphemes is unproven."),
            Self::PartialReasonUnspecified => Some("The HC-XML partial marker is retained without a stated cause; FST support for partial morphemes is unproven."),
            Self::FstPatternRootShape => Some("The root retains a pattern shape that this FST route cannot represent completely."),
            Self::FstCircumfixNoRoute => Some("The Grammar retains a circumfix shape or allomorph zone with no supported FST route."),
            Self::FstReduplicationNoRoute => Some("The Grammar retains reduplication without a complete proposal route."),
            Self::FstProcessNotEmittable => Some("The Grammar retains a morphological process that the FST cannot emit completely."),
            Self::FstShapeNotInSurfaceTable => Some("The Grammar retains a shape without a supported final surface-table spelling."),
            Self::DuplicateFeatureBundle | Self::ProvisionalPhonemeFeatures
            | Self::StoredAnalysisNoLongerParses | Self::StoredAnalysisIncomplete
            | Self::StoredAnalysisBudgetReached | Self::StoredAnalysisExtraReading
            | Self::ShadowedAlternate | Self::LooseDeletion | Self::DeletionTailFilter
            | Self::ImportWarning(_) => None,
        }
    }

    /// Stable group label for a diagnostic code.
    pub fn group_name(&self) -> String {
        check_diagnostic_metadata(self).map_or_else(
            || match self {
                Self::ImportWarning(code) => {
                    let code = ImportWarningCode::from_wire_or_unregistered(code);
                    crate::grammar_health::import_catalog::import_warning_metadata(code)
                        .group_name
                        .to_string()
                }
                _ => unreachable!("every check code has check-diagnostic metadata"),
            },
            |metadata| metadata.group_name.to_string(),
        )
    }

    /// The level every diagnostic with this code carries.
    pub fn level(&self) -> DiagnosticLevel {
        match (check_diagnostic_metadata(self), self) {
            (Some(metadata), _) => metadata.level,
            (None, Self::ImportWarning(code)) => {
                let code = ImportWarningCode::from_wire_or_unregistered(code);
                crate::grammar_health::import_catalog::import_warning_metadata(code).level
            }
            (None, _) => unreachable!("every check code has check-diagnostic metadata"),
        }
    }
}

struct CheckDiagnosticMetadata {
    group_name: &'static str,
    level: DiagnosticLevel,
    advice: DiagnosticAdvice,
}

/// Each level's rationale is in docs/grammar-diagnostics.md.
fn check_diagnostic_metadata(code: &GrammarHealthCode) -> Option<CheckDiagnosticMetadata> {
    use crate::grammar_health::import_catalog::{
        ALLOMORPHS_HELP, MODELLING_HELP, PARSER_HELP, STEMS_HELP,
    };
    use DiagnosticLevel::{Error, Info, Warning};
    let (title, level, explanation, guidance, places, help) = match code {
        GrammarHealthCode::UndeclaredSegment => (
            "Missing segment definition", Warning,
            "A loaded allomorph or morphological rule uses a segment absent from the grammar's declared phoneme inventory. Check the description for the form and segment; this check does not inspect every natural-class reference.",
            "In Lexicon > Lexicon Edit, check the named form's spelling. If the spelling is intended, add its phoneme and grapheme representation in Grammar > Phonemes; for an inserted compound-rule segment, check the named rule in Grammar > Compound Rules instead.",
            vec![place("lexiconEdit", "Form"), place("phonemeEdit", "In Orthography as"), place("compoundRuleAdvancedEdit", "Output")], ALLOMORPHS_HELP,
        ),
        GrammarHealthCode::DuplicateFeatureBundle => (
            "Duplicate segment features", Error,
            "Two declared phonemes have the same phonological feature values, so feature-based lookup cannot distinguish them. This check runs only when a phonological feature system exists.",
            "In Grammar > Phonemes, select each named phoneme and open its Phonological Features chooser. Correct missing or unintended values if the sounds must be distinguished. If the feature match is intentional, preserve it and report a parser limitation if that distinction is needed.",
            vec![place("phonemeEdit", "Phonological Features")], ALLOMORPHS_HELP,
        ),
        GrammarHealthCode::StemWithoutCategory => (
            "Stem has no category", Error,
            "This stem is marked partial because its grammatical category is missing. Its category restrictions cannot be enforced as authored.",
            "In Lexicon > Lexicon Edit, open the named entry and set Grammatical Info. > Category for its stem analysis.",
            vec![place("lexiconEdit", "Grammatical Info. > Category")], STEMS_HELP,
        ),
        GrammarHealthCode::InflectionalAffixWithoutTemplateSlot => (
            "Inflectional affix has no slot", Error,
            "This inflectional affix is marked partial because it has no template slot. PanGloss can retain a partial rule with incomplete template restrictions. Check the finding against the intended template restrictions.",
            "In Grammar > Category Edit > the category's Affix Templates, right-click the intended slot and choose Add inflectional affix(es) to that slot. Select the existing affix. In Lexicon > Lexicon Edit, check Grammatical Info. > Category and Slots for its inflectional analysis.",
            vec![place("posEdit", "Affix Templates"), place("lexiconEdit", "Grammatical Info. > Slots")], MODELLING_HELP,
        ),
        GrammarHealthCode::UnclassifiedAffix => (
            "Affix is unclassified", Error,
            "The affix has neither an inflectional nor a derivational analysis. It is partial and can attach without the intended classification restrictions.",
            "In Lexicon > Lexicon Edit, classify the affix's Grammatical Info. as inflectional or derivational if that describes it, then supply the category and restrictions that analysis requires.",
            vec![place("lexiconEdit", "Grammatical Info.")], MODELLING_HELP,
        ),
        GrammarHealthCode::PartialReasonUnspecified => (
            "Partial reason is unknown", Error,
            "The grammar marks this morpheme partial but records no reason. PanGloss cannot identify a specific missing FieldWorks field from this finding.",
            "Inspect the named morpheme and its grammatical analysis in Lexicon > Lexicon Edit. If the analysis is complete, report the finding with its description and PanGloss version; no specific correction has been verified.",
            vec![], MODELLING_HELP,
        ),
        GrammarHealthCode::ProvisionalPhonemeFeatures => (
            "Phoneme has no features", Info,
            "This grammar uses a natural class requiring a phonological feature value. An authored phoneme has no features, so PanGloss excludes it from such classes while keeping its explicit segment-list memberships. Unconstrained classes still match it.",
            "In Grammar > Phonemes, select the named phoneme and assign its Phonological Features to replace this provisional definition.",
            vec![place("phonemeEdit", "Phonological Features")], ALLOMORPHS_HELP,
        ),
        GrammarHealthCode::StoredAnalysisNoLongerParses => (
            "Stored analysis changed", Info,
            "A FieldWorks stored analysis is absent from PanGloss's confirmed analyses for its wordform. The reported forward-synthesis trace shows authored phonological rules that changed the surface, or explains why the loss could not be attributed to a rule.",
            "Check whether the named rule is meant to apply to these morphs. If so, update or remove the stored analysis in Lexicon > Lexicon Edit. If not, restrict the rule's environment in Grammar > Phonological Rules.",
            vec![place("PhonologicalRuleEdit", "Environment"), place("lexiconEdit", "Analysis")], ALLOMORPHS_HELP,
        ),
        GrammarHealthCode::StoredAnalysisIncomplete => (
            "Stored analysis not checked", Warning,
            "PanGloss could not finish comparing a wordform's FieldWorks stored analyses with its own analyses, usually because analyzing the wordform reached the parser's work cap. The description names the wordform and the reason. Whether those stored analyses still parse is unknown; the other wordforms were still compared.",
            "No FieldWorks correction is established: the stored analyses may still parse. If the wordform should analyze quickly, look for rules or affixes that can apply to it many times, such as optional phonological rules or null affixes. If the grammar is correct, report the wordform with its description and PanGloss version.",
            vec![], PARSER_HELP,
        ),
        GrammarHealthCode::StoredAnalysisBudgetReached => (
            "Analysis check stopped early", Info,
            "The default grammar check compares FieldWorks stored analyses with PanGloss's analyses in sorted wordform order, and stops once a fixed total amount of analysis work is spent so that the check stays fast. The description names the first wordform that was not compared and how many remain. Whether their stored analyses still parse is unknown.",
            "No FieldWorks correction is needed. To compare every wordform, run pangloss grammar-health with --stored-analyses=all; on a large project that can take minutes.",
            vec![], PARSER_HELP,
        ),
        GrammarHealthCode::StoredAnalysisExtraReading => (
            "Parse has no stored analysis", Info,
            "PanGloss parses this wordform to a Reading that none of its approved FieldWorks analyses matches, so the parser offers a Reading the approved set does not contain. It is a fact about the grammar, not an error: the approved set may be incomplete, or the grammar may overgenerate. The same words that carry an extra Reading are listed per word, with their missing and matched counts, under stored_analysis_words. An extra can also come from a recorded Rust-versus-C# parser divergence (for example the metathesis entries 127, 132 and 133 in docs/divergences); it is reported anyway. Guessed roots are not reported.",
            "Compare the named morphs with the wordform's approved analyses in Lexicon > Lexicon Edit. If the Reading is correct, approve it. If it is wrong, find the allomorph, environment or rule that lets it parse and narrow it.",
            vec![place("lexiconEdit", "Analysis")], PARSER_HELP,
        ),
        GrammarHealthCode::ShadowedAlternate => (
            "Alternate is shadowed", Warning,
            "No word can select this allomorph: an earlier alternate of the same entry or affix is eligible wherever this one is, and HermitCrab takes the first eligible alternate. Only identical or empty conditions are counted as covering, so every reported alternate is proven; the description names the earlier alternate and the FieldWorks allomorph GUIDs that are safe to act on. Reported only by pangloss grammar-health --shadowed.",
            "In Lexicon > Lexicon Edit, open the named entry. Remove the allomorph (or, for an affix, its alternate form) whose GUID is listed as removable, or move it before the allomorph that shadows it and give it a narrower environment. Act only on the removable GUIDs named in the description.",
            vec![place("lexiconEdit", "Allomorphs")], ALLOMORPHS_HELP,
        ),
        GrammarHealthCode::LooseDeletion => (
            "Deletion rule too general", Warning,
            "This phonological rule deletes a segment of a class next to a segment of the same class (or a wider one), and nothing requires the two to be the same segment. It therefore deletes any member of the class after (or before) any member, not only an identical one such as a geminate. When PanGloss analyses a word it must undo the deletion, so it restores a member of the class at every such position, which multiplies the analyses and the work for long words and compounds. Rules with a variable that ties the input to its neighbour, a single-segment input, or a narrower input class are not reported.",
            "In Grammar > Phonological Rules, open the named rule. If it should delete only the second half of a geminate, write one right-hand side per segment (for example k \u{2192} \u{2205} / k __), or give the segments phonological features and bind the input and its neighbour with the same variable. If the wide deletion is intended, narrow the input class or the environment.",
            vec![place("PhonologicalRuleEdit", "Environment")], PARSER_HELP,
        ),
        GrammarHealthCode::DeletionTailFilter => (
            "Deletion filter", Info,
            "When PanGloss analyses a word it must undo every deletion rule. For a rule that deletes a segment found only in suffixes, it can restore the segment only where the rest of the word can follow it, which saves work. It does this only for a grammar without phonological features, where every phonological rule changes one segment, joins several segments into one, or inserts one segment at every place at once, and every affix and compound leaves its base in one unchanged piece. The description says which rules this applies to, or what stops it. If one rule alone keeps the whole grammar out, the description names it; if several do, or the grammar has features, nothing is reported. A single deletion is left out when a root or prefix holds the segment, when the rule takes several segments at once, or when its test would be too large. A supplied root holding such a segment switches the filter off for that session. Where the filter acts, the restored segments of one gap are also held together as one set of sounds.",
            "No FieldWorks correction is needed. The filter is meant to change no reading; if a word parses only with it off, report the grammar and the word. Change the grammar only if the description of a rule shows that it does not do what you meant.",
            vec![], PARSER_HELP,
        ),
        GrammarHealthCode::FstPatternRootShape => (
            "Pattern root has no FST route", Warning,
            "The lexical pattern root is retained in the Grammar but its complete spelling set has no supported FST route.",
            "Use the full morphological parser for this grammar. If the pattern is intentional, report the named root and PanGloss version; no FieldWorks correction is established.",
            vec![], PARSER_HELP,
        ),
        GrammarHealthCode::FstCircumfixNoRoute => (
            "Circumfix has no FST route", Warning,
            "A retained circumfix or allomorph zone has no complete structural FST route. A circumfix half dropped during import does not cause this finding.",
            "Use the full morphological parser. For an intentional HC-XML circumfix, report the named rule and PanGloss version; no FieldWorks correction is established.",
            vec![], PARSER_HELP,
        ),
        GrammarHealthCode::FstReduplicationNoRoute => (
            "Reduplication has no FST route", Warning,
            "A retained reduplication rule has neither a peel route nor a structural synthesis route in the FST proposer.",
            "Use the full morphological parser. Report the named HC-XML rule and PanGloss version if the reduplication is intentional; changing its linguistic meaning is not a verified remedy.",
            vec![], PARSER_HELP,
        ),
        GrammarHealthCode::FstProcessNotEmittable => (
            "Process has no FST route", Warning,
            "A retained morphological output action or allomorph has no complete emission route after structural synthesis has been considered.",
            "Use the full morphological parser and report the named rule with the PanGloss version. Do not remove a legitimate process merely to enable the FST.",
            vec![], PARSER_HELP,
        ),
        GrammarHealthCode::FstShapeNotInSurfaceTable => (
            "Shape lacks surface spelling", Warning,
            "A retained root or affix shape has no spelling in the final surface table. Undeclared-segment findings take precedence for the same authored item.",
            "Use the full morphological parser and inspect the named shape and its character table. Report an intentional multi-table grammar with the PanGloss version; no fixed FieldWorks correction is established.",
            vec![], PARSER_HELP,
        ),
        GrammarHealthCode::ImportWarning(_) => return None,
    };
    Some(CheckDiagnosticMetadata {
        group_name: title,
        level,
        advice: DiagnosticAdvice {
            title,
            explanation,
            guidance,
            fieldworks_places: places,
            help_body: Some(help),
        },
    })
}

pub(super) fn place(tool: &str, field: &str) -> FieldWorksPlace {
    FieldWorksPlace {
        tool: tool.to_string(),
        field: field.to_string(),
    }
}

pub(super) fn diagnostic_advice(code: &GrammarHealthCode) -> Option<DiagnosticAdvice> {
    match code {
        GrammarHealthCode::ImportWarning(wire) => {
            crate::grammar_health::import_catalog::import_diagnostic_advice(
                &ImportWarningCode::from_wire_or_unregistered(wire),
            )
        }
        _ => check_diagnostic_metadata(code).map(|metadata| metadata.advice),
    }
}

pub(super) fn check_guidance(
    code: &GrammarHealthCode,
    _subjects: &[GrammarHealthSubject],
) -> Option<String> {
    check_diagnostic_metadata(code).map(|metadata| metadata.advice.guidance.to_string())
}

pub(super) fn diagnostic_help_path(code: &GrammarHealthCode) -> Option<String> {
    diagnostic_advice(code).map(|_| format!("docs/diagnostics/{}.md", code.wire()))
}

impl serde::Serialize for GrammarHealthCode {
    fn serialize<S>(&self, serializer: S) -> Result<S::Ok, S::Error>
    where
        S: serde::Serializer,
    {
        serializer.serialize_str(self.wire())
    }
}

impl<'de> serde::Deserialize<'de> for GrammarHealthCode {
    fn deserialize<D>(deserializer: D) -> Result<Self, D::Error>
    where
        D: serde::Deserializer<'de>,
    {
        let wire = String::deserialize(deserializer)?;
        Ok(match wire.as_str() {
            "hc-undeclared-segment" => Self::UndeclaredSegment,
            "hc-duplicate-feature-bundle" => Self::DuplicateFeatureBundle,
            "hc-stem-no-grammatical-category" => Self::StemWithoutCategory,
            "hc-inflectional-affix-missing-template-slot" => {
                Self::InflectionalAffixWithoutTemplateSlot
            }
            "hc-unclassified-affix" => Self::UnclassifiedAffix,
            "hc-partial-reason-unspecified" => Self::PartialReasonUnspecified,
            "provisional.phoneme-features" => Self::ProvisionalPhonemeFeatures,
            "grammar.stored-analysis.no-longer-parses" => Self::StoredAnalysisNoLongerParses,
            "grammar.stored-analysis.incomplete" => Self::StoredAnalysisIncomplete,
            "grammar.stored-analysis.budget-reached" => Self::StoredAnalysisBudgetReached,
            "grammar.stored-analysis.extra-reading" => Self::StoredAnalysisExtraReading,
            "grammar.allomorph.shadowed" => Self::ShadowedAlternate,
            "grammar.rule.loose-deletion" => Self::LooseDeletion,
            "grammar.rule.deletion-tail-filter" => Self::DeletionTailFilter,
            "fst.pattern-root-shape" => Self::FstPatternRootShape,
            "fst.circumfix-no-route" => Self::FstCircumfixNoRoute,
            "fst.reduplication-no-route" => Self::FstReduplicationNoRoute,
            "fst.process-not-emittable" => Self::FstProcessNotEmittable,
            "fst.shape-not-in-surface-table" => Self::FstShapeNotInSurfaceTable,
            _ => Self::ImportWarning(wire),
        })
    }
}

#[cfg(test)]
mod tests;
