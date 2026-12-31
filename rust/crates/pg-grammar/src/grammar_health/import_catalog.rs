//! The linguist-facing catalog for import warning codes: one exhaustive entry per code holds its level, title, explanation, guidance and FieldWorks places.
//!
//! `pg-snapshot` owns only the code's variant and wire string. Adding a code there fails to compile here until its entry is written.

use pg_snapshot::{fieldworks_paths, DiagnosticLevel, FwClass, ImportWarningCode};

/// Shared help for grammar-wide advice. These are CommonMark fragments with no page chrome.
pub const MODELLING_HELP: &str =
    include_str!("../../help/modelling-a-grammar-the-parser-can-use.md");
pub const ALLOMORPHS_HELP: &str = include_str!("../../help/allomorphs-and-environments.md");
pub const STEMS_HELP: &str = include_str!("../../help/stems-and-the-lexicon.md");
pub const PARSER_HELP: &str = include_str!("../../help/parser-behavior.md");
pub const WORD_FAILURE_HELP: &str = include_str!("../../help/reading-why-a-word-fails.md");

/// One verified FieldWorks destination and an optional editable field name.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FieldWorksPlace {
    /// FieldWorks tool ID accepted by Motif's FieldWorks link resolver.
    pub tool: String,
    /// Field name verified for this correction, or empty when only the tool is known.
    pub field: String,
}

/// Stable, shareable advice for one registered diagnostic code.
#[derive(Debug, Clone, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiagnosticAdvice {
    /// Short human-readable label for this kind of finding.
    pub title: &'static str,
    /// One sentence describing the actual import or compiler behavior.
    pub explanation: &'static str,
    /// The next step for the grammar author; may contain `{subject}`.
    pub guidance: &'static str,
    /// Verified FieldWorks destinations; an empty list means none is established.
    pub fieldworks_places: Vec<FieldWorksPlace>,
    /// Optional reusable CommonMark help fragment.
    pub help_body: Option<&'static str>,
}

/// One code's level and owned advice.
struct ImportCodeEntry {
    level: DiagnosticLevel,
    advice: DiagnosticAdvice,
}

fn entry(
    level: DiagnosticLevel,
    title: &'static str,
    explanation: &'static str,
    guidance: &'static str,
    places: &[(&str, &str)],
    help_body: Option<&'static str>,
) -> ImportCodeEntry {
    let advice = DiagnosticAdvice {
        title,
        explanation,
        guidance,
        fieldworks_places: places
            .iter()
            .map(|(tool, field)| {
                fieldworks_path(tool).unwrap_or_else(|| {
                    panic!("warning catalog references an unverified FieldWorks tool: {tool}")
                });
                FieldWorksPlace {
                    tool: (*tool).to_owned(),
                    field: (*field).to_owned(),
                }
            })
            .collect(),
        help_body,
    };
    ImportCodeEntry { level, advice }
}

/// Tool IDs with established FieldWorks navigation paths.
fn fieldworks_path(tool: &str) -> Option<&'static str> {
    match tool {
        "lexiconEdit" => Some(fieldworks_paths::LEXICON_EDIT),
        "posEdit" => Some(fieldworks_paths::GRAMMAR_CATEGORY_EDIT),
        "phonemeEdit" => Some(fieldworks_paths::GRAMMAR_PHONEMES),
        "PhonologicalRuleEdit" => Some(fieldworks_paths::GRAMMAR_PHONOLOGICAL_RULES),
        "naturalClassedit" => Some(fieldworks_paths::GRAMMAR_NATURAL_CLASSES),
        "EnvironmentEdit" => Some(fieldworks_paths::GRAMMAR_ENVIRONMENTS),
        "compoundRuleAdvancedEdit" => Some(fieldworks_paths::GRAMMAR_COMPOUND_RULES),
        "AdhocCoprohibEdit" => Some(fieldworks_paths::GRAMMAR_AD_HOC_RULES),
        "phonologicalFeaturesAdvancedEdit" => Some(fieldworks_paths::GRAMMAR_PHONOLOGICAL_FEATURES),
        "variantEntryTypeEdit" => Some(fieldworks_paths::LISTS_VARIANT_TYPES),
        _ => None,
    }
}

/// The exhaustive match makes a new import code fail to compile until its entry is written here; unknown codes have none.
fn catalog_entry(code: &ImportWarningCode) -> Option<ImportCodeEntry> {
    use ImportWarningCode::*;
    let entry = match code {
        FwdataDanglingReference => entry(
            DiagnosticLevel::Warning,
            "Reference to a missing item",
            "An item refers to a target that is absent from the imported project data, so that reference cannot be followed.",
            "Use the finding description to identify the affected item and field. No single FieldWorks correction is known for this kind. If the project opens and shows the intended data, report the finding and PanGloss version to PanGloss; ask FieldWorks support for help if the project data is damaged.",
            &[],
            Some(PARSER_HELP),
        ),
        FwdataUnexpectedClass => entry(
            DiagnosticLevel::Warning,
            "Item of an unexpected type",
            "A reference resolves to an item class that the field being imported does not accept.",
            "Use the finding description to identify the affected item and field. No single FieldWorks correction is known for this kind. If the project opens and shows the intended data, report the finding and PanGloss version to PanGloss; ask FieldWorks support for help if the project data is damaged.",
            &[],
            Some(PARSER_HELP),
        ),
        FwdataMissingRequiredField => entry(
            DiagnosticLevel::Warning,
            "Required source value is missing",
            "A required source value was absent at the owner and field identified in the warning.",
            "Use the finding description to identify the affected item and field. No single FieldWorks correction is known for this kind. If the project opens and shows the intended data, report the finding and PanGloss version to PanGloss; ask FieldWorks support for help if the project data is damaged.",
            &[],
            Some(PARSER_HELP),
        ),
        FwdataMissingLangProject => entry(
            DiagnosticLevel::Warning,
            "Missing language project",
            "The imported project data does not contain its required language project.",
            "Open the intended project in FieldWorks and save it. If FieldWorks cannot open it, use File > Restore a Project... with a known good backup; if it opens normally, report the reading failure to PanGloss.",
            &[],
            Some(PARSER_HELP),
        ),
        FwdataOnlyFirstUsed => entry(
            DiagnosticLevel::Info,
            "Only the first phoneme set is used",
            "This import path reads the first phoneme set and ignores later sets.",
            "In Grammar > Phonemes, check that the intended inventory appears in the first set. If it does, no change is needed; otherwise report the limitation before reorganizing the project.",
            &[("phonemeEdit", "")],
            Some(MODELLING_HELP),
        ),
        FwdataEmptyRepresentation => entry(
            DiagnosticLevel::Warning,
            "Item has no usable representation",
            "A phoneme, boundary marker, or terminal mapping has no usable text representation.",
            "For a phoneme, inspect In Orthography as in Grammar > Phonemes. For an affix process terminal mapping, inspect Allomorphs > Affix Process Rule in Lexicon > Lexicon Edit and correct an unintended phoneme reference or spelling. No editable boundary field has been verified; report that case.",
            &[("phonemeEdit", "In Orthography as"), ("lexiconEdit", "Allomorphs > Affix Process Rule")],
            Some(MODELLING_HELP),
        ),
        FwdataUnrecognizedEnumValue => entry(
            DiagnosticLevel::Warning,
            "Unrecognized FieldWorks value",
            "A source value is not recognized by this importer.",
            "Use the finding description to identify the affected item and field. No single FieldWorks correction is known for this kind. If the project opens and shows the intended data, report the finding and PanGloss version to PanGloss; ask FieldWorks support for help if the project data is damaged.",
            &[],
            Some(PARSER_HELP),
        ),
        FwdataStaleAdhocProhibition => entry(
            DiagnosticLevel::Warning,
            "Stale ad hoc prohibition",
            "An ad hoc morpheme rule names an inflectional affix whose slot is outside every enabled template.",
            "In Grammar > Ad hoc Rules, inspect Key Morpheme and Other Morpheme(s); in Grammar > Category Edit, inspect the affix's Affix Templates. Restore the intended assignment if the affix should be usable.",
            &[("AdhocCoprohibEdit", "Key Morpheme"), ("AdhocCoprohibEdit", "Other Morpheme(s)"), ("posEdit", "Affix Templates")],
            Some(PARSER_HELP),
        ),
        FwdataNoUsableAllomorphs => entry(
            DiagnosticLevel::Error,
            "No usable allomorphs",
            "The lexical entry has no allomorph the importer can use.",
            "In Lexicon > Lexicon Edit, inspect Lexeme Form and Allomorphs, including Morph Type. Correct an empty or incorrect form; if the form is accurate, review the specific finding explaining why PanGloss skipped it.",
            &[("lexiconEdit", "Lexeme Form"), ("lexiconEdit", "Allomorphs")],
            Some(STEMS_HELP),
        ),
        FwdataUnknownMorphTypeGuid => entry(
            DiagnosticLevel::Warning,
            "Unknown morph type reference",
            "The allomorph has a morph-type GUID that is not recognized as a known FieldWorks morph type.",
            "In Lexicon > Lexicon Edit, inspect the named form's Morph Type. Select the intended type if the classification is wrong; if FieldWorks shows the correct type, report the reading failure to PanGloss.",
            &[("lexiconEdit", "Morph Type")],
            Some(PARSER_HELP),
        ),
        FwdataReferenceNotInScope => entry(
            DiagnosticLevel::Warning,
            "Reference outside item scope",
            "An affix process output mapping refers to an input part outside the process's own input list.",
            "In Lexicon > Lexicon Edit, inspect Allomorphs > Affix Process Rule. Correct a mapping to use an intended input part in that rule; if FieldWorks shows a valid rule, report the mapping and reference details.",
            &[("lexiconEdit", "Allomorphs > Affix Process Rule")],
            Some(PARSER_HELP),
        ),
        FwdataInvalidParserParameter => entry(
            DiagnosticLevel::Warning,
            "Invalid parser setting",
            "A parser parameter has a value this importer cannot use.",
            "In the Words area, open Parser > Edit Parser Parameters... and correct the named setting if it is malformed. If the saved setting is valid, report the reading failure to PanGloss.",
            &[],
            Some(PARSER_HELP),
        ),
        InvalidSourceActiveParser => entry(
            DiagnosticLevel::Warning,
            "Unsupported active parser",
            "PanGloss could not determine a supported active parser from the saved project.",
            "In the Words area, open Parser > Choose Parser and check the selected parser. If FieldWorks shows the intended parser, save the project and retry; report the reading failure to PanGloss if it persists.",
            &[],
            Some(PARSER_HELP),
        ),
        InvalidSourceDuplicateGuid => entry(
            DiagnosticLevel::Warning,
            "Duplicate FieldWorks identity",
            "Two source items share an identity that must be unique.",
            "Report the named records to FieldWorks support and PanGloss. Internal identities are not editable grammar fields. Restore a known good backup if FieldWorks cannot open the project.",
            &[],
            Some(PARSER_HELP),
        ),
        InvalidSourceMissingGuid => entry(
            DiagnosticLevel::Warning,
            "Missing FieldWorks identity",
            "A source item has no stable identity for import.",
            "Report the record details to FieldWorks support and PanGloss. No verified editable identity field repairs this finding; restore a known good backup if the project cannot open.",
            &[],
            Some(PARSER_HELP),
        ),
        FwdataConflictingSpellingMarks => entry(
            DiagnosticLevel::Warning,
            "Wordform marked both correct and incorrect",
            "Two wordforms that differ only in case or normalization carry opposite spelling marks; the check treats the form as incorrect.",
            "In Words > Analyses, find the wordforms that differ only in case or normalization and set their Spelling Status to the same value (or undecided), then retry the import.",
            &[],
            Some(PARSER_HELP),
        ),
        FwdataWritingSystemStoreUnreadable => entry(
            DiagnosticLevel::Warning,
            "Writing system data unavailable",
            "The project writing-system data could not be read.",
            "In Tools > Configure > Set up Vernacular Writing Systems... and Set up Analysis Writing Systems..., check the project data and retry the import.",
            &[],
            Some(PARSER_HELP),
        ),
        FwdataMissingWritingSystemLdml => entry(
            DiagnosticLevel::Warning,
            "Writing system LDML missing",
            "No LDML file was found for the project's default vernacular writing system, so default word characters are used.",
            "In Tools > Configure > Set up Vernacular Writing Systems..., ensure the project's WritingSystemStore contains an LDML file for the default vernacular writing system, or import a .fwbackup that includes it.",
            &[],
            Some(PARSER_HELP),
        ),
        SnapshotDanglingReference => entry(
            DiagnosticLevel::Warning,
            "Missing snapshot reference",
            "Snapshot validation found a reference whose target is absent.",
            "Use the finding description to identify the affected item and field. No single FieldWorks correction is known for this kind. If the project opens and shows the intended data, report the finding and PanGloss version to PanGloss; ask FieldWorks support for help if the project data is damaged.",
            &[],
            Some(PARSER_HELP),
        ),
        SnapshotFeatureStructureUnresolved => entry(
            DiagnosticLevel::Warning,
            "Unresolved feature structure",
            "A snapshot reference to a feature or value cannot be resolved in the source data.",
            "Use the finding description to identify the affected item and field. No single FieldWorks correction is known for this kind. If the project opens and shows the intended data, report the finding and PanGloss version to PanGloss; ask FieldWorks support for help if the project data is damaged.",
            &[],
            Some(PARSER_HELP),
        ),
        SnapshotRuleFeatureUnresolved => entry(
            DiagnosticLevel::Warning,
            "Unresolved rule or exception feature",
            "A rule or exception feature reference resolves to neither an inflection class nor an exception feature.",
            "In Grammar > Phonological Rules, inspect the named rule's required or excluded rule features. The unresolved target may be an inflection class or an exception feature.",
            &[("PhonologicalRuleEdit", "")],
            Some(PARSER_HELP),
        ),
        SnapshotReferenceOutOfScope => entry(
            DiagnosticLevel::Warning,
            "Snapshot reference out of scope",
            "A sense references a grammatical analysis outside its owning entry's analysis list.",
            "In Lexicon > Lexicon Edit, inspect the sense's Grammatical Info. and select the intended analysis belonging to that entry. If FieldWorks already displays a valid analysis, report the conversion problem.",
            &[("lexiconEdit", "Grammatical Info.")],
            Some(PARSER_HELP),
        ),
        PhonemeNoRepresentation => entry(
            DiagnosticLevel::Warning,
            "Phoneme has no representation",
            "The phoneme has no grapheme representation available to the parser.",
            "In Grammar > Phonemes, select the named phoneme. Under In Orthography as, use Insert Grapheme and enter the spelling used in lexical forms. If the phoneme already has that spelling, report the loading failure to PanGloss.",
            &[("phonemeEdit", "In Orthography as")],
            Some(MODELLING_HELP),
        ),
        PhonemeNfdCollision => entry(
            DiagnosticLevel::Warning,
            "Phoneme representation collision",
            "A phoneme spelling collides with an earlier phoneme or boundary after Unicode normalization.",
            "In Grammar > Phonemes, compare the named phoneme's In Orthography as values. Correct an unintended duplicate; retain a linguistically intentional distinction and report the limitation.",
            &[("phonemeEdit", "In Orthography as")],
            Some(MODELLING_HELP),
        ),
        PhonemeFeatureUnresolved => entry(
            DiagnosticLevel::Error,
            "Unresolved phoneme feature value",
            "A phoneme feature structure contains an unresolved feature or value.",
            "In Grammar > Phonemes, select the named phoneme and open the chooser for Phonological Features. Reselect the intended feature values. If a feature or value is missing, check Grammar > Phonological Features; report the finding if FieldWorks already shows valid values.",
            &[("phonemeEdit", "Phonological Features"), ("phonologicalFeaturesAdvancedEdit", "")],
            Some(PARSER_HELP),
        ),
        PhonemeComplexFeatureUnsupported => entry(
            DiagnosticLevel::Error,
            "Unsupported phoneme feature value",
            "The phoneme has a complex feature value this parser cannot represent.",
            "In Grammar > Phonemes, keep the intended analysis and report it if the value is valid; use a supported value only when linguistically equivalent.",
            &[("phonemeEdit", "Phonological Features"), ("phonologicalFeaturesAdvancedEdit", "")],
            Some(PARSER_HELP),
        ),
        BoundaryNfdCollision => entry(
            DiagnosticLevel::Warning,
            "Boundary representation collision",
            "A boundary marker representation normalizes to an earlier phoneme or boundary representation, so the later item is not distinct to the parser.",
            "Compare any named phoneme's In Orthography as values in Grammar > Phonemes. No editable FieldWorks boundary field has been verified; report an intentional collision to PanGloss or FieldWorks support.",
            &[],
            Some(MODELLING_HELP),
        ),
        BoundaryNoRepresentation => entry(
            DiagnosticLevel::Warning,
            "Boundary marker has no representation",
            "The boundary marker has no usable representation.",
            "Use the description to identify the marker. No editable FieldWorks boundary field has been verified; report the missing representation to PanGloss or FieldWorks support.",
            &[],
            Some(MODELLING_HELP),
        ),
        BoundaryMorphMarkerUnresolved => entry(
            DiagnosticLevel::Warning,
            "Unresolved morpheme boundary",
            "The compiler cannot resolve its fixed morpheme-boundary representation (+) and uses a null boundary instead.",
            "Report the project and boundary details to PanGloss. No configurable FieldWorks parser setting or verified editable field selects this compiler boundary.",
            &[],
            Some(PARSER_HELP),
        ),
        NatclassSegmentsMemberUnresolved => entry(
            DiagnosticLevel::Warning,
            "Unresolved natural class member",
            "An explicit segment-list natural class contains a phoneme that cannot be resolved, so the whole class is skipped.",
            "In Grammar > Natural Classes, select the named class and open the Phonemes chooser. Select the intended existing phonemes. Add a missing language phoneme in Grammar > Phonemes first; if all members are present, report the loading failure.",
            &[("naturalClassedit", "Phonemes")],
            Some(MODELLING_HELP),
        ),
        NatclassMatchesUnlisted => entry(
            DiagnosticLevel::Warning,
            "Natural class matches unlisted sounds",
            "A natural class listed by its sounds matches, as FieldWorks's parser does, every sound that fits the feature values of the listed ones: for each feature they all have, any of their values or no value. A feature one of them lacks does not restrict it. So it can match sounds the list leaves out.",
            "In Grammar > Natural Classes, compare the listed phonemes with the ones named in the message. To keep a sound out, give it a phonological feature value that differs from every listed phoneme.",
            &[("naturalClassedit", "Phonemes")],
            Some(MODELLING_HELP),
        ),
        NatclassFeatureConstraintUnresolved => entry(
            DiagnosticLevel::Error,
            "Unresolved natural class feature",
            "A feature-defined natural class has an unresolved feature constraint; other constraints can still load.",
            "In Grammar > Natural Classes, select the named class and open the Phonological Features chooser. Reselect the intended values, checking Grammar > Phonological Features if a feature or value is missing. Report the finding if the definition is already valid.",
            &[("naturalClassedit", "Phonological Features"), ("phonologicalFeaturesAdvancedEdit", "")],
            Some(MODELLING_HELP),
        ),
        NatclassComplexFeatureUnsupported => entry(
            DiagnosticLevel::Error,
            "Unsupported natural class feature",
            "A natural-class constraint uses a complex feature value the parser cannot represent; remaining constraints may still load.",
            "In Grammar > Natural Classes, keep valid feature data and report the unsupported value, or use an equivalent supported constraint if one exists.",
            &[("naturalClassedit", "Phonological Features")],
            Some(MODELLING_HELP),
        ),
        PhonComplexFeatureUnsupported => entry(
            DiagnosticLevel::Warning,
            "Unsupported complex feature",
            "A phonological feature definition uses a complex value the parser cannot represent.",
            "In Grammar > Phonological Features, preserve the intended feature system and report the unsupported value unless an equivalent closed feature is appropriate.",
            &[("phonologicalFeaturesAdvancedEdit", "")],
            Some(PARSER_HELP),
        ),
        FeatureNegatedValueUnsupported => entry(
            DiagnosticLevel::Error,
            "Negated feature value",
            "A feature structure holds a negated value. The parser cannot represent it and FieldWorks' own HermitCrab parser fails to load the project too, so no parser is built.",
            "Find the feature structure named in the finding and remove the negated value, or rewrite it as a positive value: in Grammar > Category Edit > Inflection Features, in Lexicon > Lexicon Edit under Grammatical Info, or in the rule's feature fields.",
            &[("posEdit", "Inflection Features"), ("lexiconEdit", "Grammatical Info")],
            Some(PARSER_HELP),
        ),
        StemNameBuildFailed => entry(
            DiagnosticLevel::Warning,
            "Stem allomorph label could not be loaded",
            "The stem allomorph label could not be represented in the compiled grammar.",
            "In Grammar > Category Edit, inspect Stem Allomorph Labels and the label's Feature Sets. Correct an invalid feature reference; if FieldWorks shows a valid definition, report the loading failure.",
            &[("posEdit", "Stem Allomorph Labels > Feature Sets")],
            Some(STEMS_HELP),
        ),
        StemNameEmptyRegions => entry(
            DiagnosticLevel::Warning,
            "Stem allomorph label has no feature sets",
            "The stem allomorph label has no non-empty inflection feature set.",
            "In Grammar > Category Edit, inspect Stem Allomorph Labels > Feature Sets and supply an intended Feature Set if the label should constrain an allomorph. Otherwise remove an unintended label assignment in Lexicon > Lexicon Edit.",
            &[("posEdit", "Stem Allomorph Labels > Feature Sets")],
            Some(STEMS_HELP),
        ),
        CompoundRuleBuildFailed => entry(
            DiagnosticLevel::Warning,
            "Compound rule could not be loaded",
            "The compound rule could not be represented in the compiled grammar.",
            "In Grammar > Compound Rules, check the rule's constituent categories; report it if those categories are valid.",
            &[("compoundRuleAdvancedEdit", "")],
            Some(PARSER_HELP),
        ),
        CompoundSidePosUnresolved => entry(
            DiagnosticLevel::Error,
            "Unresolved compound category",
            "A compound rule input or output refers to a grammatical category that cannot be resolved.",
            "In Grammar > Compound Rules, inspect Category on the named input or output and select the intended existing category.",
            &[("compoundRuleAdvancedEdit", "Category")],
            Some(PARSER_HELP),
        ),
        CompoundSideExceptionFeatureUnresolved => entry(
            DiagnosticLevel::Error,
            "Unresolved compound exception feature",
            "A compound rule exception refers to a feature that cannot be resolved.",
            "In Grammar > Compound Rules, repair the named exception feature reference if it is stale.",
            &[("compoundRuleAdvancedEdit", "Exception \"Features\"")],
            Some(PARSER_HELP),
        ),
        CompoundSideFeaturesIgnored => entry(
            DiagnosticLevel::Warning,
            "Compound member inflection features ignored",
            "A compound rule states inflection features for a head or an exocentric member. Only the non-head of an endocentric rule uses them, to choose its stem form.",
            "In Grammar > Compound Rules, the stated features have no effect on this side; remove them if they were not intended.",
            &[("compoundRuleAdvancedEdit", "")],
            Some(PARSER_HELP),
        ),
        MsaBuildFailed => entry(
            DiagnosticLevel::Warning,
            "Grammatical analysis could not be loaded",
            "The grammatical analysis could not be represented in the compiled grammar.",
            "In Lexicon > Lexicon Edit, inspect the named sense's Grammatical Info. and Grammatical Info. Details. Check Category and the feature values named in the finding. Correct an unintended value; if the analysis is valid, report the loading failure to PanGloss.",
            &[("lexiconEdit", "Grammatical Info.")],
            Some(STEMS_HELP),
        ),
        MsaNoAllomorphs => entry(
            DiagnosticLevel::Error,
            "No usable entry allomorphs",
            "The lexical entry has no allomorph available to this analysis.",
            "In Lexicon > Lexicon Edit, inspect Lexeme Form, Allomorphs and Morph Type. Resolve the specific allomorph loading findings before adding a new form.",
            &[("lexiconEdit", "Lexeme Form"), ("lexiconEdit", "Allomorphs")],
            Some(STEMS_HELP),
        ),
        MsaNoRuleFormAllomorphs => entry(
            DiagnosticLevel::Error,
            "Analysis has no usable affix form",
            "This analysis has no usable affix-form allomorph.",
            "In Lexicon > Lexicon Edit, inspect Allomorphs, their forms, Morph Type and Environments. Review the specific finding for each rejected form.",
            &[("lexiconEdit", "Allomorphs")],
            Some(STEMS_HELP),
        ),
        MsaExceptionFeatureUnresolved => entry(
            DiagnosticLevel::Error,
            "Unresolved analysis exception feature",
            "The analysis refers to an exception feature that cannot be resolved.",
            "In Lexicon > Lexicon Edit, inspect Grammatical Info. Details and the named Exception \"Features\", From Exception \"Features\", or To Exception \"Features\" field. Reselect the intended existing item; if the selection is already valid, report the loading failure.",
            &[("lexiconEdit", "Exception \"Features\""), ("lexiconEdit", "From Exception \"Features\""), ("lexiconEdit", "To Exception \"Features\"")],
            Some(STEMS_HELP),
        ),
        MsaInflectionClassUnresolved => entry(
            DiagnosticLevel::Error,
            "Unresolved analysis inflection class",
            "The analysis's inflection-class reference cannot be resolved.",
            "In Lexicon > Lexicon Edit, inspect Grammatical Info. Details and the named Inflection Class, From Inflection Class, or To Inflection Class field. Select the intended existing class. Use Grammar > Category Edit > Inflection Class Info to check its definition if it is missing.",
            &[("lexiconEdit", "Inflection Class"), ("lexiconEdit", "From Inflection Class"), ("lexiconEdit", "To Inflection Class"), ("posEdit", "Inflection Class Info")],
            Some(STEMS_HELP),
        ),
        MsaStemNameUnresolved => entry(
            DiagnosticLevel::Error,
            "Unresolved stem allomorph label",
            "The analysis's required stem allomorph label cannot be resolved.",
            "In Lexicon > Lexicon Edit, inspect From Stem Allomorph Label. In Grammar > Category Edit, check Stem Allomorph Labels and select the intended existing label.",
            &[("lexiconEdit", "From Stem Allomorph Label"), ("posEdit", "Stem Allomorph Labels")],
            Some(STEMS_HELP),
        ),
        MsaLexEntryInflTypeUnresolved => entry(
            DiagnosticLevel::Error,
            "Unresolved entry inflection type",
            "An analysis refers to an entry inflection type that cannot be resolved.",
            "In Lexicon > Lexicon Edit, check Variant Type on the variant entry. In Lists > Variant Types, check that the intended irregularly inflected type exists, then reselect it if the reference is stale. If FieldWorks shows the correct type, report the loading failure.",
            &[("lexiconEdit", "Variant Type"), ("variantEntryTypeEdit", "")],
            Some(STEMS_HELP),
        ),
        VariantComponentUnresolved => entry(
            DiagnosticLevel::Warning,
            "Unresolved variant component",
            "A variant refers to an entry or sense that cannot be resolved.",
            "In Lexicon > Lexicon Edit, inspect Variant of and select the intended entry or sense. If FieldWorks displays it correctly, report the reference.",
            &[("lexiconEdit", "Variant of")],
            Some(STEMS_HELP),
        ),
        AllomorphUnsegmentable => entry(
            DiagnosticLevel::Warning,
            "Allomorph could not be segmented",
            "The allomorph spelling cannot be divided into the parser's phoneme and boundary inventory.",
            "In Lexicon > Lexicon Edit, check Lexeme Form or Allomorphs > Form and its Environments as named in the finding. Correct unintended spelling. If the spelling is intended, check Grammar > Phonemes > In Orthography as for every phoneme used in it; report a valid form or environment that still cannot be loaded.",
            &[("lexiconEdit", "Allomorphs > Form")],
            Some(ALLOMORPHS_HELP),
        ),
        AllomorphMorphTypeUnsupported => entry(
            DiagnosticLevel::Warning,
            "Unsupported allomorph morph type",
            "The allomorph's morph type is not supported for this compiler path. For a simulfix or suprafix written as literal text, C# HermitCrab skips the form silently; this warning is PanGloss-only.",
            "In Lexicon > Lexicon Edit, check the named morph type and report the case if the source analysis is valid.",
            &[("lexiconEdit", "Morph Type")],
            Some(PARSER_HELP),
        ),
        AllomorphMorphTypeUnsupportedAsRuleForm => entry(
            DiagnosticLevel::Info,
            "Loaded through separate parts",
            "A circumfix or discontiguous phrase has a whole form that is not loaded as a rule form; its separate parts are loaded through their own path.",
            "In Lexicon > Lexicon Edit, no change is needed when the separate parts are the intended parser representation.",
            &[("lexiconEdit", "Morph Type")],
            Some(ALLOMORPHS_HELP),
        ),
        AllomorphNotRuleForm => entry(
            DiagnosticLevel::Warning,
            "Allomorph cannot be used as an affix",
            "An affix form is empty, or an infix has no position environment, so this allomorph cannot be loaded through that affix-rule path.",
            "In Lexicon > Lexicon Edit, inspect Allomorphs > Form or Infix Positions as identified by the warning description. Supply missing source data only if the allomorph should be an affix.",
            &[("lexiconEdit", "Allomorphs > Form"), ("lexiconEdit", "Allomorphs > Infix Positions")],
            Some(ALLOMORPHS_HELP),
        ),
        AllomorphReduplicationInvalid => entry(
            DiagnosticLevel::Warning,
            "Invalid reduplication form",
            "The allomorph's reduplication pattern is malformed, so it was skipped.",
            "In Lexicon > Lexicon Edit, correct the pattern in Allomorphs > Form so every bracketed class has an index that appears in the environment.",
            &[("lexiconEdit", "Allomorphs > Form")],
            Some(MODELLING_HELP),
        ),
        AllomorphProcessBuildFailed => entry(
            DiagnosticLevel::Warning,
            "Affix process could not be loaded",
            "The affix process mappings could not be represented in the compiled grammar.",
            "In Lexicon > Lexicon Edit, open Allomorphs > Affix Process Rule and inspect the named input or output part. Correct an unintended mapping to the rule's own input or to the intended phoneme or natural class. An input part that is only a word boundary (#) cannot be loaded, as in FieldWorks; remove it or add the segments it should match. A phoneme inserted by the process needs a form in the project's default vernacular writing system on its first code. If the rule is valid in FieldWorks, report it to PanGloss.",
            &[("lexiconEdit", "Allomorphs > Affix Process Rule")],
            Some(ALLOMORPHS_HELP),
        ),
        AllomorphInflectionClassUnresolved => entry(
            DiagnosticLevel::Error,
            "Unresolved allomorph inflection class",
            "The allomorph refers to an inflection class that cannot be resolved.",
            "In Lexicon > Lexicon Edit, open the named form's Inflection Classes chooser and select the intended existing class. In Grammar > Category Edit > Inflection Class Info, check that class's definition if it is missing. If the assignment is valid, report the loading failure.",
            &[("lexiconEdit", "Allomorphs > Inflection Classes"), ("posEdit", "Inflection Class Info")],
            Some(ALLOMORPHS_HELP),
        ),
        AllomorphFeatureBuildFailed => entry(
            DiagnosticLevel::Warning,
            "Allomorph features could not be loaded",
            "The allomorph's morphosyntactic features could not be represented.",
            "In Lexicon > Lexicon Edit, inspect Allomorphs > Required Features and reselect valid intended values. If FieldWorks already shows valid feature data, report the loading failure.",
            &[("lexiconEdit", "Allomorphs > Required Features")],
            Some(ALLOMORPHS_HELP),
        ),
        AllomorphEnvironmentBuildFailed => entry(
            DiagnosticLevel::Warning,
            "Allomorph environment could not be loaded",
            "The allomorph environment could not be converted for parsing.",
            "In Lexicon > Lexicon Edit, inspect Environments on the named Lexeme Form or Allomorphs. In Grammar > Environments, check the selected environment's String Representation. Correct unintended phonemes, natural-class abbreviations, or notation; if the restriction is valid, report the loading failure.",
            &[("lexiconEdit", "Allomorphs > Environments"), ("EnvironmentEdit", "String Representation")],
            Some(ALLOMORPHS_HELP),
        ),
        CircumfixMissingHalf => entry(
            DiagnosticLevel::Error,
            "Circumfix is missing a half",
            "The circumfix entry does not have both required prefix and suffix parts.",
            "In Lexicon > Lexicon Edit, check that Lexeme Form has Morph Type circumfix and that Allomorphs contains both a prefix and a suffix, each with its own Form and Morph Type. Add the missing half if the entry is intended to be a circumfix; report the finding if both halves are already present.",
            &[("lexiconEdit", "Allomorphs"), ("lexiconEdit", "Morph Type")],
            Some(ALLOMORPHS_HELP),
        ),
        CircumfixEnvironmentCombinationSkipped => entry(
            DiagnosticLevel::Warning,
            "Circumfix environment combination skipped",
            "An environment prevented this circumfix-half combination from being compiled.",
            "In Lexicon > Lexicon Edit, inspect Environments on both parts under Allomorphs. In Grammar > Environments, inspect their String Representation. If both express the intended restriction, report this unsupported combination.",
            &[("lexiconEdit", "Allomorphs > Environments"), ("EnvironmentEdit", "String Representation")],
            Some(ALLOMORPHS_HELP),
        ),
        CompileFailed => entry(
            DiagnosticLevel::Error,
            "Grammar compilation failed",
            "The grammar input could not be compiled, so parsing is unavailable.",
            "Use the error description to locate and correct malformed grammar input. If FieldWorks accepts the input, report the unsupported construct with this diagnostic.",
            &[],
            Some(PARSER_HELP),
        ),
        LimitPartsOfSpeech => entry(
            DiagnosticLevel::Error,
            "Too many parts of speech",
            "PanGloss supports at most 63 parts of speech, counting every subcategory at every depth. This project has more, so no parser is built.",
            "In Grammar > Category Edit, merge or delete unused categories and subcategories until the total is 63 or fewer.",
            &[("posEdit", "Category")],
            Some(PARSER_HELP),
        ),
        LimitFeatureValues => entry(
            DiagnosticLevel::Error,
            "Too many values in one feature",
            "PanGloss supports at most 63 values in one morphosyntactic or phonological feature. The named feature has more, so no parser is built.",
            "Open the named feature and merge or delete its unused values until it has 63 or fewer: Grammar > Phonological Features for a phonological feature, Grammar > Category Edit > Inflection Features for a morphosyntactic one.",
            &[("phonologicalFeaturesAdvancedEdit", ""), ("posEdit", "Inflection Features")],
            Some(PARSER_HELP),
        ),
        LimitMprFeatures => entry(
            DiagnosticLevel::Error,
            "Too many inflection classes and exception features",
            "PanGloss assigns 32-bit identities to inflection classes (every subclass counted), exception features and entry inflection types together. This project exceeds that identity space, so no parser is built.",
            "Report the inventory count and diagnostic to the parser maintainers. Inspect inflection classes in Grammar > Category Edit > Inflection Class Info, exception features in the Exception Features list, and entry inflection types in Lists > Variant Types.",
            &[("posEdit", "Inflection Class Info"), ("variantEntryTypeEdit", "")],
            Some(PARSER_HELP),
        ),
        EnvironmentMissingNaturalClass => entry(
            DiagnosticLevel::Info,
            "Environment names a missing natural class",
            "A phonological environment names a natural class that does not exist. PanGloss discards the entire environment, including its other contexts, as FieldWorks and C# HermitCrab do. This can make an allomorph available in more positions.",
            "In Grammar > Natural Classes, define the named class or correct its abbreviation in Grammar > Environments. Check the allomorph's intended distribution in Lexicon > Lexicon Edit > Allomorphs > Environments.",
            &[("EnvironmentEdit", "String Representation"), ("lexiconEdit", "Allomorphs > Environments")],
            Some(ALLOMORPHS_HELP),
        ),
        EnvironmentInvalid => entry(
            DiagnosticLevel::Warning,
            "Invalid phonological environment",
            "The environment expression could not be parsed and is ignored as a restriction.",
            "In Grammar > Environments, check String Representation for phonological environment '{subject}'; in Lexicon > Lexicon Edit, Allomorphs > Environments shows where it is attached. An environment uses / and _ to separate the surrounding context from the allomorph position, square brackets for a natural-class abbreviation, and # for a word boundary. Correct unintended notation or names; check phonemes in Grammar > Phonemes and class abbreviations in Grammar > Natural Classes. Roots ignore invalid restrictions, ordinary affixes also get an unrestricted pass, and an infix still needs a valid position. Report valid syntax the parser rejects.",
            &[("EnvironmentEdit", "String Representation"), ("lexiconEdit", "Allomorphs > Environments")],
            Some(ALLOMORPHS_HELP),
        ),
        TemplateSlotUnresolved => entry(
            DiagnosticLevel::Warning,
            "Affix template slot is unresolved",
            "An affix template refers to a slot that cannot be resolved.",
            "In Grammar > Category Edit, select the category and inspect Affix Templates and Affix Slots. Restore the intended slot or select an existing slot in the template if the reference is stale. If FieldWorks already shows a valid slot, report the loading failure.",
            &[("posEdit", "Affix Templates"), ("posEdit", "Affix Slots")],
            Some(PARSER_HELP),
        ),
        TemplateSlotNoRules => entry(
            DiagnosticLevel::Warning,
            "Incomplete affix slot",
            "No inflectional affixes were loaded for the named slot in its affix template, so parsing skips that slot.",
            "In Grammar > Category Edit > Affix Templates, right-click the intended slot and choose Add inflectional affix(es) to that slot. Select an appropriate existing affix only if the slot is unintentionally empty. If affixes are already assigned, resolve their individual loading findings; check Grammatical Info. > Category and Slots in Lexicon > Lexicon Edit.",
            &[("posEdit", "Affix Templates"), ("posEdit", "Affix Slots")],
            Some(PARSER_HELP),
        ),
        TemplateNoSlots => entry(
            DiagnosticLevel::Warning,
            "Empty affix template",
            "The affix template has no slots containing a loaded affix rule; slots can exist in FieldWorks and still be unavailable here.",
            "In Grammar > Category Edit > Affix Templates, inspect the named template. If an intended slot is missing, right-click STEM and choose Insert Slot before Stem or Insert Slot after Stem, then add the intended inflectional affixes to it. If slots and affixes already exist, resolve their loading findings; an intentionally unused template needs no new data.",
            &[("posEdit", "Affix Templates"), ("posEdit", "Affix Slots")],
            Some(PARSER_HELP),
        ),
        TemplateBuildFailed => entry(
            DiagnosticLevel::Warning,
            "Affix template could not be loaded",
            "The template could not be represented from its slots and inflectional affixes.",
            "In Grammar > Category Edit, check the template and its referenced slots and affixes; report a valid unsupported arrangement.",
            &[("posEdit", "Affix Templates"), ("posEdit", "Affix Slots")],
            Some(PARSER_HELP),
        ),
        NullAffixMprUnresolved => entry(
            DiagnosticLevel::Warning,
            "Unresolved null-affix restriction",
            "An internal restriction for an irregular inflection type could not be resolved.",
            "In Lists > Variant Types, inspect the named type. No editable restriction field has been verified for this registry failure; report the type and failure details to PanGloss.",
            &[("variantEntryTypeEdit", "")],
            Some(PARSER_HELP),
        ),
        NullAffixSynFsFailed => entry(
            DiagnosticLevel::Warning,
            "Null-affix features could not be loaded",
            "Features for an internally generated null affix could not be represented.",
            "In Lists > Variant Types, inspect Inflection Features and choose valid intended values. If the values are valid, report them and the detected cause to PanGloss.",
            &[("variantEntryTypeEdit", "Inflection Features")],
            Some(PARSER_HELP),
        ),
        NullAffixSegmentFailed => entry(
            DiagnosticLevel::Warning,
            "Null-affix form could not be segmented",
            "PanGloss could not build its generated empty-affix marker for this irregular inflection type.",
            "Report the type and marker details to PanGloss. The failing marker is generated internally; no verified FieldWorks form correction is known.",
            &[],
            Some(PARSER_HELP),
        ),
        RuleBuildFailed => entry(
            DiagnosticLevel::Warning,
            "Phonological rule could not be loaded",
            "The phonological rule could not be represented in the compiled grammar.",
            "In Grammar > Phonological Rules, select the named rule and inspect Rule Formula, including its input, output, and context. Correct unintended phoneme or natural-class references. If FieldWorks shows the intended rule, report the loading failure to PanGloss.",
            &[("PhonologicalRuleEdit", "")],
            Some(PARSER_HELP),
        ),
        RuleNodeDropped => entry(
            DiagnosticLevel::Warning,
            "Phonological rule part left out",
            "A part of the phonological rule names a phoneme, boundary marker or natural class that the parser could not load, so that part is left out and the rest of the rule still applies.",
            "In Grammar > Phonological Rules, select the named rule and inspect Rule Formula for the part that names the missing item. Give the phoneme a grapheme in Grammar > Phonemes, resolve a duplicate grapheme, or choose an existing item.",
            &[("PhonologicalRuleEdit", "")],
            Some(PARSER_HELP),
        ),
        FeatureConstraintUnresolved => entry(
            DiagnosticLevel::Error,
            "Unresolved rule feature constraint",
            "The rule refers to a feature-constraint object that cannot be resolved.",
            "In Grammar > Phonological Rules, inspect the named rule part. Correct a stale constraint reference; if FieldWorks displays a valid constraint, report the rule and missing-object details.",
            &[("PhonologicalRuleEdit", "")],
            Some(PARSER_HELP),
        ),
        FeatureConstraintPhonFeatureUnresolved => entry(
            DiagnosticLevel::Error,
            "Unresolved phonological feature constraint",
            "A rule constraint refers to a missing phonological feature.",
            "In Grammar > Phonological Rules, inspect the named constraint; in Grammar > Phonological Features, check the intended feature and reselect it in the rule.",
            &[("PhonologicalRuleEdit", ""), ("phonologicalFeaturesAdvancedEdit", "")],
            Some(PARSER_HELP),
        ),
        RuleFeatureUnresolved => entry(
            DiagnosticLevel::Error,
            "Unresolved phonological rule feature",
            "A phonological rule feature reference cannot be resolved.",
            "In Grammar > Phonological Rules, inspect Required Properties and Excluded Properties on the named rule. Reselect an intended existing property if the reference is stale; if FieldWorks shows a valid selection, report the loading failure.",
            &[("PhonologicalRuleEdit", "")],
            Some(PARSER_HELP),
        ),
        StrataUnknownRule => entry(
            DiagnosticLevel::Warning,
            "Unknown rule in strata",
            "The Strata parser parameter names a rule, entry or template the project does not have; the name is ignored and the rest of the strata are built.",
            "In the parser parameters, correct or remove the unknown name in the Strata field. The predefined names are Phonology, CompoundRules, Templates, Morphology and Clitics; any other name must match a phonological rule, morphological rule, affix template or lexical entry name exactly.",
            &[],
            Some(MODELLING_HELP),
        ),
        AdhocProhibitionUnresolved => entry(
            DiagnosticLevel::Warning,
            "Unresolved ad hoc prohibition",
            "An ad hoc prohibition refers to forms the compiler cannot resolve.",
            "In Grammar > Ad hoc Rules, inspect Key Morpheme and Other Morpheme(s), or Key Allomorph and Other Allomorph(s), as named in the finding. Reselect the intended existing items. If the items exist but were skipped during loading, resolve their individual findings first; report a valid rule that still cannot be loaded.",
            &[("AdhocCoprohibEdit", "")],
            Some(PARSER_HELP),
        ),
        MruleUnreachableCompacted => entry(
            DiagnosticLevel::Info,
            "Unreachable affix omitted",
            "An affix rule unreachable from the compiled grammar was compacted.",
            "No change is needed if the affix is intentionally unused. Otherwise inspect its category's Affix Templates in Grammar > Category Edit and its Grammatical Info. in Lexicon > Lexicon Edit.",
            &[("posEdit", "Affix Templates"), ("lexiconEdit", "Grammatical Info.")],
            Some(WORD_FAILURE_HELP),
        ),
        CooccurrenceTargetUnreachable => entry(
            DiagnosticLevel::Info,
            "Unused ad hoc rule omitted",
            "An ad hoc rule whose target cannot be reached in the compiled grammar was compacted.",
            "No change is needed if the rule is intentionally unused. Otherwise check its target affix's Grammatical Info. in Lexicon > Lexicon Edit and Affix Templates in Grammar > Category Edit, then review Grammar > Ad hoc Rules.",
            &[("lexiconEdit", "Grammatical Info."), ("posEdit", "Affix Templates"), ("AdhocCoprohibEdit", "")],
            Some(WORD_FAILURE_HELP),
        ),
        NaturalClassUnreferencedCompacted => entry(
            DiagnosticLevel::Info,
            "Unused natural class omitted",
            "An eligible natural class not referenced by the compiled grammar was compacted.",
            "No change is needed if the class is intentionally unused. If it should be used, inspect the relevant rule in Grammar > Phonological Rules or String Representation in Grammar > Environments.",
            &[("PhonologicalRuleEdit", ""), ("EnvironmentEdit", "String Representation")],
            Some(MODELLING_HELP),
        ),
        SourceProvenanceUnknown => entry(
            DiagnosticLevel::Warning,
            "Conversion provenance is unavailable",
            "Conversion provenance is missing or invalid, so PanGloss cannot certify the completeness of the conversion.",
            "Report the project and diagnostic details to PanGloss. No FieldWorks identity field can repair this finding; preserve source provenance when regenerating an intermediate grammar.",
            &[],
            Some(PARSER_HELP),
        ),
        SubstrateUnsegmentableForm => entry(
            DiagnosticLevel::Warning,
            "Allomorph form cannot be segmented",
            "The substrate allomorph cannot be divided using the imported phoneme and boundary inventory.",
            "In Lexicon > Lexicon Edit, check the named Lexeme Form or Allomorphs > Form. Use the finding's character position to locate unintended spelling. If the spelling is intended, check Grammar > Phonemes > In Orthography as for its phonemes; report a valid form that still cannot be loaded.",
            &[("lexiconEdit", "Allomorphs > Form")],
            Some(ALLOMORPHS_HELP),
        ),
        ProvisionalLetter | ProvisionalBoundary => entry(
            DiagnosticLevel::Info,
            "Provisional letter or boundary definition",
            "A used letter or boundary has no authored definition. PanGloss supplies a provisional definition and reports its assumption.",
            "Define the named letter in Grammar > Phonemes > In Orthography as, or the named boundary in Grammar > Boundary Markers, to replace its provisional definition.",
            &[("phonemeEdit", "In Orthography as")],
            Some(MODELLING_HELP),
        ),
        MigrationInferredSegmentWithFeatureRule => entry(
            DiagnosticLevel::Error,
            "Unlisted character matches a feature class",
            "A character inferred from an allomorph has no authored phonological features yet matches a feature-defined natural class.",
            "If the character is a language phoneme, define its In Orthography as and Phonological Features in Grammar > Phonemes. Otherwise correct the unintended allomorph spelling in Lexicon > Lexicon Edit.",
            &[("phonemeEdit", "In Orthography as"), ("phonemeEdit", "Phonological Features"), ("lexiconEdit", "Allomorphs > Form")],
            Some(MODELLING_HELP),
        ),
        UnsupportedMultiSegmentInsertion
        | UnsupportedSelfOverlappingMultiSegmentChange
        | UnsupportedSelfOverlappingMerge => {
            let shape = crate::unsupported_rules::shape_for(code)?;
            entry(
                DiagnosticLevel::Warning,
                shape.title,
                shape.explanation,
                shape.instead,
                &[("PhonologicalRuleEdit", "")],
                Some(MODELLING_HELP),
            )
        }
        SubstratePositionUnmapped => entry(
            DiagnosticLevel::Warning,
            "Allomorph character position is unmapped",
            "PanGloss's character-position mapping failed for this allomorph.",
            "In Lexicon > Lexicon Edit, inspect the named position in the form. Correct an unintended character; if FieldWorks displays the intended spelling, report the mapping problem and diagnostic details.",
            &[("lexiconEdit", "Allomorphs > Form")],
            Some(ALLOMORPHS_HELP),
        ),
        Unregistered(_) => return None,
    };
    Some(entry)
}

/// The advice for a registered code; `None` for an unregistered one.
pub fn import_diagnostic_advice(code: &ImportWarningCode) -> Option<DiagnosticAdvice> {
    catalog_entry(code).map(|entry| entry.advice)
}

pub struct ImportWarningMetadata {
    pub group_name: &'static str,
    pub level: DiagnosticLevel,
    /// `None` only for unknown codes; registered informational findings have explicit no-fix advice.
    pub guidance: Option<String>,
}

impl ImportWarningMetadata {
    pub fn guidance_for_subject(
        &self,
        subject_name: Option<&str>,
        subject_class: Option<FwClass>,
    ) -> Option<String> {
        let subject_name = subject_name
            .filter(|name| !name.trim().is_empty())
            .map(str::to_string)
            .unwrap_or_else(|| {
                format!(
                    "the {}",
                    subject_class.map_or("item", fieldworks_subject_kind_label)
                )
            });
        self.guidance
            .as_ref()
            .map(|template| template.replace("{subject}", &subject_name))
    }
}

/// The linguist-facing fallback label for a FieldWorks source kind.
pub fn fieldworks_subject_kind_label(kind: FwClass) -> &'static str {
    match kind {
        FwClass::LexEntry => "lexical entry",
        FwClass::LexSense => "sense",
        FwClass::MoForm => "form",
        FwClass::MoStemMsa
        | FwClass::MoInflAffMsa
        | FwClass::MoDerivAffMsa
        | FwClass::MoUnclassifiedAffixMsa => "grammatical analysis",
        FwClass::LexEntryInflType => "entry inflection type",
        FwClass::MoStemName => "stem name",
        FwClass::MoInflClass => "inflection class",
        FwClass::MoInflAffixTemplate => "affix template",
        FwClass::MoInflAffixSlot => "affix template slot",
        FwClass::MoCompoundRule => "compound rule",
        FwClass::MoAdhocProhib => "ad-hoc prohibition",
        FwClass::PhPhonemeSet => "phoneme set",
        FwClass::PhPhoneme => "phoneme",
        FwClass::PhBdryMarker => "boundary marker",
        FwClass::PhNaturalClass => "natural class",
        FwClass::PhEnvironment => "phonological environment",
        FwClass::PhRegularRule => "phonological rule",
        FwClass::PhMetathesisRule => "metathesis rule",
        FwClass::FsFeatureSystem => "feature system",
        FwClass::FsComplexFeature => "complex phonological feature",
        FwClass::FsClosedFeature => "phonological feature",
        FwClass::FsSymFeatVal => "feature value",
        FwClass::Unknown => "item",
        FwClass::Project => "project",
    }
}

/// Display fallback used when a source object has no authored name or representation.
pub fn fieldworks_missing_name_fallback(kind: FwClass) -> &'static str {
    match kind {
        FwClass::LexEntry => "Unnamed lexical entry",
        FwClass::LexSense => "Unnamed sense",
        FwClass::MoForm => "Unnamed affix allomorph",
        FwClass::MoStemMsa
        | FwClass::MoInflAffMsa
        | FwClass::MoDerivAffMsa
        | FwClass::MoUnclassifiedAffixMsa => "Unnamed grammatical analysis",
        FwClass::LexEntryInflType => "Unnamed entry inflection type",
        FwClass::MoStemName => "Unnamed stem name",
        FwClass::MoInflClass => "Unnamed inflection class",
        FwClass::MoInflAffixTemplate => "Unnamed affix template",
        FwClass::MoInflAffixSlot => "Unnamed affix template slot",
        FwClass::MoCompoundRule => "Unnamed compound rule",
        FwClass::MoAdhocProhib => "Unnamed ad-hoc prohibition",
        FwClass::PhPhonemeSet => "Unnamed phoneme set",
        FwClass::PhPhoneme => "Unnamed phoneme",
        FwClass::PhBdryMarker => "Unnamed boundary marker",
        FwClass::PhNaturalClass => "Unnamed natural class",
        FwClass::PhEnvironment => "Unnamed phonological environment",
        FwClass::PhRegularRule => "Unnamed phonological rule",
        FwClass::PhMetathesisRule => "Unnamed metathesis rule",
        FwClass::FsFeatureSystem => "Unnamed feature system",
        FwClass::FsComplexFeature => "Unnamed complex phonological feature",
        FwClass::FsClosedFeature => "Unnamed phonological feature",
        FwClass::FsSymFeatVal => "Unnamed feature value",
        FwClass::Unknown => "Unnamed FieldWorks item",
        FwClass::Project => "Unnamed project",
    }
}

pub fn import_warning_metadata(code: ImportWarningCode) -> ImportWarningMetadata {
    match catalog_entry(&code) {
        Some(entry) => ImportWarningMetadata {
            group_name: entry.advice.title,
            level: entry.level,
            guidance: Some(entry.advice.guidance.to_owned()),
        },
        None => ImportWarningMetadata {
            group_name: "Unregistered warning code",
            level: DiagnosticLevel::Warning,
            guidance: None,
        },
    }
}

#[cfg(test)]
mod tests;
