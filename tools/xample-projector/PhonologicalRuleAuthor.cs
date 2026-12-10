using System;
using System.Collections.Generic;
using System.Linq;
using SIL.LCModel;
using SIL.LCModel.DomainServices;

namespace XampleProjector
{
	/// <summary>The authored objects a rule's contexts point at, keyed by fixture id.</summary>
	internal sealed class RuleAuthorMaps
	{
		internal Dictionary<string, IPhPhoneme> Segments;
		/// <summary>The declared boundary markers by fixture id.</summary>
		internal Dictionary<string, IPhBdryMarker> Boundaries;
		/// <summary>The well-known word-boundary marker (declared or not), for a template's initial/final boundary condition.</summary>
		internal IPhBdryMarker WordBoundary;
		internal Dictionary<string, IPhNaturalClass> NaturalClasses;
		internal Dictionary<string, IPartOfSpeech> PartsOfSpeech;
		internal Dictionary<string, ICmPossibility> MprFeatures;
		internal Dictionary<string, IFsClosedFeature> Features;
	}

	/// <summary>
	/// Writes <see cref="PhonologicalRuleModel"/>s as IPhRegularRule/IPhMetathesisRule in LangProject.PhonologicalDataOA.PhonRulesOS, in the
	/// order HCLoader applies them (OrderNumber is the index, HCLoader.cs:315). Nothing here refuses: <see cref="PhonologicalRuleParser"/>
	/// has already proved each shape is one LCM holds and HCLoader loads back unchanged.
	/// </summary>
	internal static class PhonologicalRuleAuthor
	{
		/// <summary>True when HCLoader needs the word-boundary marker for this rule (a template boundary condition).</summary>
		internal static bool NeedsWordBoundary(PhonologicalRuleModel rule) =>
			rule.IsMetathesis
				? rule.Structure.InitialBoundary || rule.Structure.FinalBoundary
				: rule.Subrules.Any(s => (s.Left?.InitialBoundary ?? false) || (s.Right?.FinalBoundary ?? false));

		internal static void Author(LcmCache cache, GrammarModel grammar, RuleAuthorMaps maps, AuthorResult result)
		{
			var data = cache.LanguageProject.PhonologicalDataOA;
			var ruleFeatures = new Dictionary<string, IPhPhonRuleFeat>();
			foreach (var rule in grammar.PhonologicalRules)
			{
				if (rule.IsMetathesis)
					AuthorMetathesis(cache, data, rule, maps, result);
				else
					AuthorRewrite(cache, data, rule, maps, ruleFeatures, result);
			}
		}

		private static void AuthorRewrite(LcmCache cache, IPhPhonData data, PhonologicalRuleModel model, RuleAuthorMaps maps,
			Dictionary<string, IPhPhonRuleFeat> ruleFeatures, AuthorResult result)
		{
			var rule = cache.ServiceLocator.GetInstance<IPhRegularRuleFactory>().Create();
			data.PhonRulesOS.Add(rule);
			rule.Name.SetAnalysisDefaultWritingSystem(model.Name);
			// HCLoader.cs:2062-2080: 0 left-to-right iterative, 1 right-to-left iterative, 2 simultaneous.
			rule.Direction = model.MultipleApplicationOrder == "leftToRightIterative" ? 0 : model.MultipleApplicationOrder == "rightToLeftIterative" ? 1 : 2;
			result.Note(model.Id, rule.Guid, "PhRegularRule");

			// One constraint per phonological feature per rule, as the rule editor creates them (PhonologicalFeatureChooserDlg.cs:132-136).
			var constraints = new Dictionary<string, IPhFeatureConstraint>();
			var variableFeatures = model.Variables.ToDictionary(v => v.Id, v => v.FeatureId);
			IPhFeatureConstraint Constraint(string variableId)
			{
				var featureId = variableFeatures[variableId];
				if (!constraints.TryGetValue(featureId, out var constraint))
				{
					constraint = cache.ServiceLocator.GetInstance<IPhFeatureConstraintFactory>().Create();
					data.FeatConstraintsOS.Add(constraint);
					constraint.FeatureRA = maps.Features[featureId];
					constraints[featureId] = constraint;
				}
				return constraint;
			}

			foreach (var context in model.Input)
				CreateSimple(cache, context, c => rule.StrucDescOS.Add(c), maps, Constraint);

			for (var i = 0; i < model.Subrules.Count; i++)
			{
				var subrule = model.Subrules[i];
				// A new rule already holds one subrule (PhRegularRule.SetDefaultValuesAfterInit); the rest are added.
				IPhSegRuleRHS rhs;
				if (i == 0)
				{
					rhs = rule.RightHandSidesOS[0];
				}
				else
				{
					rhs = cache.ServiceLocator.GetInstance<IPhSegRuleRHSFactory>().Create();
					rule.RightHandSidesOS.Add(rhs);
				}

				foreach (var id in subrule.RequiredPartOfSpeechIds)
					rhs.InputPOSesRC.Add(maps.PartsOfSpeech[id]);
				foreach (var id in subrule.RequiredMprFeatureIds)
					rhs.ReqRuleFeatsRC.Add(RuleFeature(cache, data, id, maps, ruleFeatures));
				foreach (var id in subrule.ExcludedMprFeatureIds)
					rhs.ExclRuleFeatsRC.Add(RuleFeature(cache, data, id, maps, ruleFeatures));
				foreach (var context in subrule.Output)
					CreateSimple(cache, context, c => rhs.StrucChangeOS.Add(c), maps, Constraint);
				CreateEnvironment(cache, data, subrule.Left, c => rhs.LeftContextOA = c, maps, Constraint);
				CreateEnvironment(cache, data, subrule.Right, c => rhs.RightContextOA = c, maps, Constraint);
			}
		}

		/// <summary>An MPR feature as a rule feature: HCLoader maps a CmPossibility item to its MprFeature (HCLoader.cs:2659-2672).</summary>
		private static IPhPhonRuleFeat RuleFeature(LcmCache cache, IPhPhonData data, string mprId, RuleAuthorMaps maps, Dictionary<string, IPhPhonRuleFeat> ruleFeatures)
		{
			if (!ruleFeatures.TryGetValue(mprId, out var feature))
			{
				feature = cache.ServiceLocator.GetInstance<IPhPhonRuleFeatFactory>().Create();
				data.PhonRuleFeatsOA.PossibilitiesOS.Add(feature);
				feature.ItemRA = maps.MprFeatures[mprId];
				ruleFeatures[mprId] = feature;
			}
			return feature;
		}

		private static void AuthorMetathesis(LcmCache cache, IPhPhonData data, PhonologicalRuleModel model, RuleAuthorMaps maps, AuthorResult result)
		{
			var rule = cache.ServiceLocator.GetInstance<IPhMetathesisRuleFactory>().Create();
			data.PhonRulesOS.Add(rule);
			rule.Name.SetAnalysisDefaultWritingSystem(model.Name);
			// HCLoader.cs:2157-2170: 0 and 2 load left-to-right, 1 right-to-left.
			rule.Direction = model.MultipleApplicationOrder == "rightToLeftIterative" ? 1 : 0;
			result.Note(model.Id, rule.Guid, "PhMetathesisRule");

			// A word-boundary condition is the description's first or last context, never a node (HCLoader.cs:2175, 2202, 2397-2409).
			var offset = model.Structure.InitialBoundary ? 1 : 0;
			if (model.Structure.InitialBoundary)
				CreateWordBoundary(cache, c => rule.StrucDescOS.Add(c), maps);
			foreach (var context in model.Structure.Contexts)
				CreateSimple(cache, context, c => rule.StrucDescOS.Add(c), maps, id => throw new InvalidOperationException("unreachable: a metathesis context carries no variable"));
			if (model.Structure.FinalBoundary)
				CreateWordBoundary(cache, c => rule.StrucDescOS.Add(c), maps);

			// StrucChange is "leftEnv rightSwitch middle leftSwitch rightEnv" (kidx order, ConstantAdditions.cs). HCLoader names the context at
			// the right-switch index "r" and the left-switch one "l" (HCLoader.cs:2181-2186) and sets LeftSwitchName "r", exactly as
			// XmlLanguageLoader names the leftSwitch element "r" (XmlLanguageLoader.cs:1022-1032), so the leftSwitch attribute is the
			// RIGHT switch index. Only the switches are set; HCLoader names every other context by its position, which no rule reads.
			var indices = new[] { -1, -1, -1, -1, -1 };
			indices[PhMetathesisRuleTags.kidxRightSwitch] = model.LeftSwitchPosition + offset;
			indices[PhMetathesisRuleTags.kidxLeftSwitch] = model.RightSwitchPosition + offset;
			rule.SetStrucChangeIndices(indices, false);
		}

		/// <summary>
		/// One environment side: nothing, one context, or a sequence of them. A context that is a member of a sequence or an iteration is owned by
		/// PhonologicalDataOA.ContextsOS and only referenced (HCLoaderTests.cs:1130-1140); a lone one is owned by the subrule.
		/// </summary>
		private static void CreateEnvironment(LcmCache cache, IPhPhonData data, RuleTemplateModel template, Action<IPhPhonContext> attach, RuleAuthorMaps maps,
			Func<string, IPhFeatureConstraint> constraint)
		{
			if (template == null)
				return;
			// HCLoader reads a word boundary only as the first context of a left environment or the last of a right one (HCLoader.cs:2125, 2140).
			var makers = new List<Func<Action<IPhPhonContext>, IPhPhonContext>>();
			if (template.InitialBoundary)
				makers.Add(a => CreateWordBoundary(cache, c => a(c), maps));
			foreach (var context in template.Contexts)
			{
				var captured = context;
				makers.Add(a => CreateContext(cache, data, captured, a, maps, constraint));
			}
			if (template.FinalBoundary)
				makers.Add(a => CreateWordBoundary(cache, c => a(c), maps));

			if (makers.Count == 1)
			{
				makers[0](attach);
				return;
			}
			var sequence = cache.ServiceLocator.GetInstance<IPhSequenceContextFactory>().Create();
			attach(sequence);
			foreach (var make in makers)
				sequence.MembersRS.Add(make(c => data.ContextsOS.Add(c)));
		}

		/// <summary>An environment context: a simple one, or OptionalSegmentSequence as an IPhIterationContext over one member or a sequence.</summary>
		private static IPhPhonContext CreateContext(LcmCache cache, IPhPhonData data, RuleContextModel model, Action<IPhPhonContext> attach, RuleAuthorMaps maps,
			Func<string, IPhFeatureConstraint> constraint)
		{
			if (model.Kind != RuleContextKind.Optional)
				return CreateSimple(cache, model, c => attach(c), maps, constraint);

			var iteration = cache.ServiceLocator.GetInstance<IPhIterationContextFactory>().Create();
			attach(iteration);
			iteration.Minimum = model.Min;
			iteration.Maximum = model.Max;
			if (model.Members.Count == 1)
			{
				iteration.MemberRA = CreateSimple(cache, model.Members[0], c => data.ContextsOS.Add(c), maps, constraint);
				return iteration;
			}
			var sequence = cache.ServiceLocator.GetInstance<IPhSequenceContextFactory>().Create();
			data.ContextsOS.Add(sequence);
			foreach (var member in model.Members)
				sequence.MembersRS.Add(CreateSimple(cache, member, c => data.ContextsOS.Add(c), maps, constraint));
			iteration.MemberRA = sequence;
			return iteration;
		}

		/// <summary>A simple context. It is attached to its owner before any reference is set: an unowned LCM object has no cache-backed properties.</summary>
		private static IPhSimpleContext CreateSimple(LcmCache cache, RuleContextModel model, Action<IPhSimpleContext> attach, RuleAuthorMaps maps,
			Func<string, IPhFeatureConstraint> constraint)
		{
			switch (model.Kind)
			{
				case RuleContextKind.Segment:
				{
					var context = cache.ServiceLocator.GetInstance<IPhSimpleContextSegFactory>().Create();
					attach(context);
					context.FeatureStructureRA = maps.Segments[model.SegmentId];
					return context;
				}
				case RuleContextKind.MorphBoundary:
				{
					var context = cache.ServiceLocator.GetInstance<IPhSimpleContextBdryFactory>().Create();
					attach(context);
					context.FeatureStructureRA = maps.Boundaries[model.BoundaryId];
					return context;
				}
				case RuleContextKind.NaturalClass:
				{
					var context = cache.ServiceLocator.GetInstance<IPhSimpleContextNCFactory>().Create();
					attach(context);
					context.FeatureStructureRA = maps.NaturalClasses[model.NaturalClassId];
					foreach (var variable in model.PlusVariableIds)
						context.PlusConstrRS.Add(constraint(variable));
					foreach (var variable in model.MinusVariableIds)
						context.MinusConstrRS.Add(constraint(variable));
					return context;
				}
				default:
					throw new InvalidOperationException($"unreachable: context kind {model.Kind} is not a simple context");
			}
		}

		private static IPhSimpleContext CreateWordBoundary(LcmCache cache, Action<IPhSimpleContext> attach, RuleAuthorMaps maps)
		{
			var context = cache.ServiceLocator.GetInstance<IPhSimpleContextBdryFactory>().Create();
			attach(context);
			context.FeatureStructureRA = maps.WordBoundary;
			return context;
		}
	}
}
