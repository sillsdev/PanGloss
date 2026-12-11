using System.Collections.Generic;

namespace XampleProjector
{
	/// <summary>A prefix/suffix affix subrule: "any stem" input, one literal insertion, optional gates.</summary>
	internal sealed class SubruleModel
	{
		internal string Id { get; set; }
		internal bool IsPrefix { get; set; }
		internal string InsertShape { get; set; }
		/// <summary>Set only for a circumfix pairing: the suffix half (InsertShape is the prefix half).</summary>
		internal string SuffixShape { get; set; }
		internal bool IsCircumfix => SuffixShape != null;
		internal IReadOnlyList<string> RequiredMprFeatureIds { get; set; } = System.Array.Empty<string>();
		internal IReadOnlyList<EnvironmentModel> RequiredEnvironments { get; set; } = System.Array.Empty<EnvironmentModel>();
	}

	/// <summary>One side (left or right) of a FieldWorks-style environment: an ordered list of terms.</summary>
	internal sealed class EnvironmentModel
	{
		internal IReadOnlyList<EnvironmentTerm> LeftTerms { get; set; } = System.Array.Empty<EnvironmentTerm>();
		internal bool LeftAnchoredAtWordStart { get; set; }
		internal IReadOnlyList<EnvironmentTerm> RightTerms { get; set; } = System.Array.Empty<EnvironmentTerm>();
		internal bool RightAnchoredAtWordEnd { get; set; }
	}

	/// <summary>
	/// One position in an environment context: exactly one of <see cref="NaturalClassId"/> /
	/// <see cref="LiteralSegmentId"/> is set, optionally wrapped as optional.
	/// </summary>
	internal sealed class EnvironmentTerm
	{
		internal string NaturalClassId { get; set; }
		internal string LiteralSegmentId { get; set; }
		internal bool Optional { get; set; }
	}

	internal sealed class MorphologicalRuleModel
	{
		internal string Id { get; set; }
		internal string RequiredPartOfSpeechId { get; set; }
		internal string OutputPartOfSpeechId { get; set; }
		internal string MorphemeId { get; set; }
		internal string Gloss { get; set; }
		/// <summary>
		/// A rule of the stratum named Clitics: an enclitic. HCLoader emits a FieldWorks enclitic entry as one such rule
		/// (no part of speech, listed in the Clitics stratum's morphologicalRules rather than in a slot) plus a stem
		/// LexicalEntry copy; <c>--enclitic-of</c> pairs the two back into one entry.
		/// </summary>
		internal bool IsClitic { get; set; }
		/// <summary>
		/// A non-clitic rule that no AffixTemplate slot names. HCLoader emits it from a derivational affix (<c>MoDerivAffMsa</c>, HCLoader.cs:932-933):
		/// required part of speech = From, output part of speech = To, no slot, listed in the Morphology stratum (<c>AddMorphologicalRule</c>, HCLoader.cs:965-973).
		/// </summary>
		internal bool IsDerivational { get; set; }
		internal IReadOnlyList<SubruleModel> Subrules { get; set; } = System.Array.Empty<SubruleModel>();
	}

	internal sealed class SlotModel
	{
		internal string Name { get; set; }
		internal bool Optional { get; set; }
		internal bool IsPrefix { get; set; }
		internal IReadOnlyList<string> RuleIds { get; set; } = System.Array.Empty<string>();
	}

	internal sealed class AffixTemplateModel
	{
		internal string Name { get; set; }
		internal string RequiredPartOfSpeechId { get; set; }
		internal IReadOnlyList<SlotModel> Slots { get; set; } = System.Array.Empty<SlotModel>();
	}

	internal sealed class AllomorphModel
	{
		internal string Id { get; set; }
		internal string Shape { get; set; }
		internal IReadOnlyList<EnvironmentModel> RequiredEnvironments { get; set; } = System.Array.Empty<EnvironmentModel>();
	}

	internal sealed class LexicalEntryModel
	{
		internal string Id { get; set; }
		internal string PartOfSpeechId { get; set; }
		internal string MorphemeId { get; set; }
		internal string Gloss { get; set; }
		/// <summary>True when the entry was declared in the stratum named Clitics (the only place an enclitic stem entry copy may live).</summary>
		internal bool InCliticsStratum { get; set; }
		internal IReadOnlyList<AllomorphModel> Allomorphs { get; set; } = System.Array.Empty<AllomorphModel>();
		internal IReadOnlyList<string> RuleFeatureIds { get; set; } = System.Array.Empty<string>();
	}

	/// <summary>type="exclude" only -- type="require" is refused before a GrammarModel is ever built.</summary>
	internal sealed class CoOccurrenceRuleModel
	{
		internal string PrimaryId { get; set; }
		internal IReadOnlyList<string> OtherIds { get; set; } = System.Array.Empty<string>();
		internal string Adjacency { get; set; }
		internal bool IsActive { get; set; } = true;
		internal bool IsAllomorphRule { get; set; }
	}

	internal sealed class PartOfSpeechModel
	{
		internal string Id { get; set; }
		internal string Name { get; set; }
	}

	/// <summary>One symbol of a phonological SymbolicFeature (LCM: an IFsSymFeatVal under an IFsClosedFeature).</summary>
	internal sealed class PhonologicalSymbolModel
	{
		internal string Id { get; set; }
		internal string Text { get; set; }
	}

	/// <summary>A phonological SymbolicFeature (LCM: an IFsClosedFeature in LangProject.PhFeatureSystemOA).</summary>
	internal sealed class PhonologicalFeatureModel
	{
		internal string Id { get; set; }
		internal string Name { get; set; }
		internal IReadOnlyList<PhonologicalSymbolModel> Symbols { get; set; } = System.Array.Empty<PhonologicalSymbolModel>();
	}

	/// <summary>One feature specification of a phoneme or feature natural class: exactly one symbol of one feature (LCM: an IFsClosedValue).</summary>
	internal sealed class FeatureValueModel
	{
		internal string FeatureId { get; set; }
		internal string SymbolId { get; set; }
	}

	internal sealed class PhonemeModel
	{
		internal string Id { get; set; }
		internal IReadOnlyList<string> Representations { get; set; } = System.Array.Empty<string>();
		/// <summary>Empty when the segment carries no FeatureValue (HCLoader then loads it with no feature struct, HCLoader.cs:2724).</summary>
		internal IReadOnlyList<FeatureValueModel> FeatureValues { get; set; } = System.Array.Empty<FeatureValueModel>();
	}

	/// <summary>A FeatureNaturalClass that declares at least one FeatureValue (LCM: an IPhNCFeatures).</summary>
	internal sealed class FeatureNaturalClassModel
	{
		internal string Id { get; set; }
		internal string Name { get; set; }
		internal IReadOnlyList<FeatureValueModel> FeatureValues { get; set; } = System.Array.Empty<FeatureValueModel>();
	}

	internal sealed class BoundaryMarkerModel
	{
		internal string Id { get; set; }
		internal string Representation { get; set; }
	}

	internal sealed class SegmentNaturalClassModel
	{
		internal string Id { get; set; }
		internal string Name { get; set; }
		internal IReadOnlyList<string> SegmentIds { get; set; } = System.Array.Empty<string>();
	}

	internal sealed class MprFeatureModel
	{
		internal string Id { get; set; }
		internal string Text { get; set; }
	}

	/// <summary>
	/// One stratum of the fixture other than Clitics and Surface, in the fixture's order, with what it holds. The membership lists carry fixture ids
	/// (a phonological rule by <see cref="PhonologicalRuleModel.Id"/>, a template by its name); a derivational rule belongs to the stratum that lists it.
	/// A grammar with more than one is authored through the ParserParameters HC/Strata string (<see cref="StrataLayout"/>).
	/// </summary>
	internal sealed class StratumModel
	{
		internal string Name { get; set; }
		internal IReadOnlyList<string> DerivationalRuleIds { get; set; } = System.Array.Empty<string>();
		internal IReadOnlyList<string> PhonologicalRuleIds { get; set; } = System.Array.Empty<string>();
		internal IReadOnlyList<string> EntryIds { get; set; } = System.Array.Empty<string>();
		internal IReadOnlyList<string> TemplateNames { get; set; } = System.Array.Empty<string>();
	}

	/// <summary>
	/// The fully-validated supported subset of one HermitCrabInput grammar.xml, ready to author into
	/// LibLCM. Every field here has already passed <see cref="GrammarParser"/>'s refusal checks --
	/// nothing downstream needs to re-check representability, only construct LCM objects.
	/// </summary>
	internal sealed class GrammarModel
	{
		internal string LanguageName { get; set; }
		internal IReadOnlyList<PartOfSpeechModel> PartsOfSpeech { get; set; } = System.Array.Empty<PartOfSpeechModel>();
		internal IReadOnlyList<PhonologicalFeatureModel> PhonologicalFeatures { get; set; } = System.Array.Empty<PhonologicalFeatureModel>();
		internal IReadOnlyList<PhonemeModel> Phonemes { get; set; } = System.Array.Empty<PhonemeModel>();
		internal IReadOnlyList<BoundaryMarkerModel> BoundaryMarkers { get; set; } = System.Array.Empty<BoundaryMarkerModel>();
		internal IReadOnlyList<SegmentNaturalClassModel> NaturalClasses { get; set; } = System.Array.Empty<SegmentNaturalClassModel>();
		internal IReadOnlyList<FeatureNaturalClassModel> FeatureNaturalClasses { get; set; } = System.Array.Empty<FeatureNaturalClassModel>();
		internal IReadOnlyList<MprFeatureModel> MprFeatures { get; set; } = System.Array.Empty<MprFeatureModel>();
		/// <summary>The strata other than Clitics, in order. One entry is HCLoader's own layout; several need the HC/Strata string.</summary>
		internal IReadOnlyList<StratumModel> Strata { get; set; } = System.Array.Empty<StratumModel>();
		/// <summary>In the order the strata list them (a stratum's rules together, strata in order), which is the order author writes PhonRulesOS in and HCLoader applies them in within each stratum.</summary>
		internal IReadOnlyList<PhonologicalRuleModel> PhonologicalRules { get; set; } = System.Array.Empty<PhonologicalRuleModel>();
		internal IReadOnlyDictionary<string, MorphologicalRuleModel> MorphologicalRules { get; set; }
		internal IReadOnlyList<AffixTemplateModel> AffixTemplates { get; set; } = System.Array.Empty<AffixTemplateModel>();
		internal IReadOnlyList<LexicalEntryModel> LexicalEntries { get; set; } = System.Array.Empty<LexicalEntryModel>();
		internal IReadOnlyList<CoOccurrenceRuleModel> MorphemeCoOccurrenceRules { get; set; } = System.Array.Empty<CoOccurrenceRuleModel>();
		internal IReadOnlyList<CoOccurrenceRuleModel> AllomorphCoOccurrenceRules { get; set; } = System.Array.Empty<CoOccurrenceRuleModel>();

		/// <summary>Present-but-not-authored attributes, recorded for the response's "unmapped" array.</summary>
		internal IReadOnlyList<string> Unmapped { get; set; } = System.Array.Empty<string>();
	}
}
