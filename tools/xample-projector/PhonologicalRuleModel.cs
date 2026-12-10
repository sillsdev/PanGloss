using System.Collections.Generic;

namespace XampleProjector
{
	internal enum RuleContextKind
	{
		/// <summary>A literal segment (LCM: IPhSimpleContextSeg).</summary>
		Segment,
		/// <summary>The morpheme boundary "+" (LCM: IPhSimpleContextBdry on the well-known morph-boundary marker).</summary>
		MorphBoundary,
		/// <summary>A natural class, optionally carrying alpha variables (LCM: IPhSimpleContextNC).</summary>
		NaturalClass,
		/// <summary>OptionalSegmentSequence (LCM: IPhIterationContext over a sequence).</summary>
		Optional,
	}

	/// <summary>One position of a rule's input, output, environment or structural description.</summary>
	internal sealed class RuleContextModel
	{
		internal RuleContextKind Kind { get; set; }
		/// <summary>The fixture id of the element that declared it; set only where a metathesis switch can name it.</summary>
		internal string ElementId { get; set; }
		internal string SegmentId { get; set; }
		internal string BoundaryId { get; set; }
		internal string NaturalClassId { get; set; }
		/// <summary>Variables the natural-class context agrees with (LCM: PlusConstrRS), by VariableFeature id.</summary>
		internal IReadOnlyList<string> PlusVariableIds { get; set; } = System.Array.Empty<string>();
		/// <summary>Variables it disagrees with (LCM: MinusConstrRS).</summary>
		internal IReadOnlyList<string> MinusVariableIds { get; set; } = System.Array.Empty<string>();
		/// <summary>For <see cref="RuleContextKind.Optional"/>: min, max (-1 = unbounded) and the members, none of which is itself optional.</summary>
		internal int Min { get; set; }
		internal int Max { get; set; }
		internal IReadOnlyList<RuleContextModel> Members { get; set; } = System.Array.Empty<RuleContextModel>();
	}

	/// <summary>A PhoneticTemplate: contexts plus the word-boundary conditions HCLoader turns into anchors (HCLoader.cs:2090-2096, 2506-2530).</summary>
	internal sealed class RuleTemplateModel
	{
		internal bool InitialBoundary { get; set; }
		internal bool FinalBoundary { get; set; }
		internal IReadOnlyList<RuleContextModel> Contexts { get; set; } = System.Array.Empty<RuleContextModel>();
		internal bool IsEmpty => !InitialBoundary && !FinalBoundary && Contexts.Count == 0;
	}

	internal sealed class RuleVariableModel
	{
		internal string Id { get; set; }
		internal string Name { get; set; }
		internal string FeatureId { get; set; }
	}

	/// <summary>One PhonologicalSubrule (LCM: an IPhSegRuleRHS).</summary>
	internal sealed class PhonologicalSubruleModel
	{
		internal IReadOnlyList<RuleContextModel> Output { get; set; } = System.Array.Empty<RuleContextModel>();
		/// <summary>Null when the subrule has no left environment (or an empty one).</summary>
		internal RuleTemplateModel Left { get; set; }
		internal RuleTemplateModel Right { get; set; }
		internal IReadOnlyList<string> RequiredPartOfSpeechIds { get; set; } = System.Array.Empty<string>();
		internal IReadOnlyList<string> RequiredMprFeatureIds { get; set; } = System.Array.Empty<string>();
		internal IReadOnlyList<string> ExcludedMprFeatureIds { get; set; } = System.Array.Empty<string>();
	}

	/// <summary>A PhonologicalRule (LCM: IPhRegularRule) or a MetathesisRule (LCM: IPhMetathesisRule).</summary>
	internal sealed class PhonologicalRuleModel
	{
		internal string Id { get; set; }
		internal string Name { get; set; }
		internal bool IsMetathesis { get; set; }
		/// <summary>leftToRightIterative, rightToLeftIterative or simultaneous (a metathesis rule has the first two only).</summary>
		internal string MultipleApplicationOrder { get; set; } = "leftToRightIterative";
		internal IReadOnlyList<RuleVariableModel> Variables { get; set; } = System.Array.Empty<RuleVariableModel>();
		internal IReadOnlyList<RuleContextModel> Input { get; set; } = System.Array.Empty<RuleContextModel>();
		internal IReadOnlyList<PhonologicalSubruleModel> Subrules { get; set; } = System.Array.Empty<PhonologicalSubruleModel>();
		/// <summary>Metathesis only.</summary>
		internal RuleTemplateModel Structure { get; set; }
		/// <summary>Metathesis only: positions in <see cref="Structure"/>.Contexts of the contexts the leftSwitch and rightSwitch attributes name.</summary>
		internal int LeftSwitchPosition { get; set; } = -1;
		internal int RightSwitchPosition { get; set; } = -1;
	}
}
