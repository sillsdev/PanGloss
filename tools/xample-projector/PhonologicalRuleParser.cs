using System;
using System.Collections.Generic;
using System.Globalization;
using System.Linq;
using System.Xml.Linq;

namespace XampleProjector
{
	/// <summary>What a phonological rule's contexts are resolved against: the declarations GrammarParser has already validated.</summary>
	internal sealed class RuleParseContext
	{
		internal HashSet<string> SegmentIds;
		internal HashSet<string> SegmentClassIds;
		/// <summary>FeatureNaturalClasses that declare features (a featureless one is not authored, HCLoader builds its own "Any" class).</summary>
		internal HashSet<string> FeaturedClassIds;
		internal HashSet<string> FeaturelessClassIds;
		/// <summary>Boundary id -> its representation ("+" or "#").</summary>
		internal Dictionary<string, string> BoundaryRepresentations;
		internal HashSet<string> PartOfSpeechIds;
		internal HashSet<string> MprFeatureIds;
		internal HashSet<string> PhonologicalFeatureIds;
		internal Dictionary<string, string> SeenIds;
	}

	/// <summary>
	/// Reads PhonologicalRuleDefinitions into <see cref="PhonologicalRuleModel"/>s that `author` can write as IPhRegularRule and
	/// IPhMetathesisRule and HCLoader loads back as the same RewriteRule/MetathesisRule (HCLoader.cs:315-346, 2052-2208). A shape LCM cannot
	/// hold, or that HCLoader would load differently, is a named refusal, never a guess.
	/// </summary>
	internal static class PhonologicalRuleParser
	{
		internal static List<PhonologicalRuleModel> Parse(XElement language, IReadOnlyList<XElement> strata, RuleParseContext ctx)
		{
			var definitions = language.Element("PhonologicalRuleDefinitions");
			// The rules come back stratum by stratum in each stratum's listed order: author writes them in that order, and HCLoader hands each
			// stratum its own rules in the order it finds them (MoveMatchingItems keeps source order, MoveMatchingItems).
			var listed = strata.SelectMany(st => SplitIds((string)st.Attribute("phonologicalRules"))).ToList();
			if (definitions == null)
			{
				if (listed.Count > 0)
					throw new GrammarAuthorException($"Stratum@phonologicalRules lists \"{listed[0]}\" but the grammar has no PhonologicalRuleDefinitions");
				return new List<PhonologicalRuleModel>();
			}

			var byId = new Dictionary<string, PhonologicalRuleModel>();
			foreach (var el in definitions.Elements())
			{
				if (el.Name != "PhonologicalRule" && el.Name != "MetathesisRule")
					throw new GrammarAuthorException($"PhonologicalRuleDefinitions contains unsupported element <{el.Name}>");
				var id = (string)el.Attribute("id");
				IdRegistry.Register(ctx.SeenIds, id, el.Name.LocalName, firstKind =>
					$"key \"{id}\" is used by both a {firstKind} and a {el.Name.LocalName} (unsupported -- GuidMap is keyed by one document-global namespace of ids)");
				RefuseInactive(el, $"{el.Name.LocalName} \"{id}\"");
				byId[id] = el.Name == "PhonologicalRule" ? ParseRewriteRule(el, id, ctx) : ParseMetathesisRule(el, id, ctx);
			}

			// HCLoader loads every rule of the project into the one stratum it applies them in, in rule order (HCLoader.cs:315-346), or, with
			// the HC/Strata string, moves each into the stratum that names it; XmlLanguageLoader applies a stratum only the rules it lists, in
			// its listed order. The two agree only when the strata list each defined rule exactly once, and the listed order is the order author writes them in.
			var seen = new HashSet<string>();
			foreach (var id in listed)
			{
				if (!byId.ContainsKey(id))
					throw new GrammarAuthorException($"Stratum@phonologicalRules lists \"{id}\", which is not a defined phonological rule");
				if (!seen.Add(id))
					throw new GrammarAuthorException($"Stratum@phonologicalRules lists \"{id}\" twice (unsupported -- a FieldWorks rule applies once)");
			}
			foreach (var id in byId.Keys.Where(id => !seen.Contains(id)))
				throw new GrammarAuthorException($"phonological rule \"{id}\" is defined but not listed in any Stratum@phonologicalRules (unsupported -- HCLoader applies every rule of the project, so an unlisted rule would apply when no fixture stratum runs it)");
			return listed.Select(id => byId[id]).ToList();
		}

		private static PhonologicalRuleModel ParseRewriteRule(XElement el, string id, RuleParseContext ctx)
		{
			var label = $"PhonologicalRule \"{id}\"";
			var order = (string)el.Attribute("multipleApplicationOrder") ?? "leftToRightIterative";
			if (order != "leftToRightIterative" && order != "rightToLeftIterative" && order != "simultaneous")
				throw new GrammarAuthorException($"{label}: multipleApplicationOrder=\"{order}\" is not one of the DTD's values");

			var variables = ParseVariables(el.Element("VariableFeatures"), label, ctx);
			var inputSequence = el.Element("PhoneticInput")?.Element("PhoneticSequence");
			var input = inputSequence == null ? new List<RuleContextModel>() : ParseSequence(inputSequence, label + " input", variables, ctx, allowOptional: false, keepIds: false);

			var subruleElements = el.Element("PhonologicalSubrules")?.Elements("PhonologicalSubrule").ToList() ?? new List<XElement>();
			if (subruleElements.Count == 0)
				throw new GrammarAuthorException($"{label}: no PhonologicalSubrule (unsupported)");
			var subrules = new List<PhonologicalSubruleModel>();
			for (var i = 0; i < subruleElements.Count; i++)
				subrules.Add(ParseSubrule(subruleElements[i], $"{label} subrule {i}", variables, ctx));

			// HCLoader.cs:316 loads a regular rule only if its input or some subrule's output is non-empty; otherwise it silently
			// drops the whole rule, which XmlLanguageLoader would keep as a rule that rewrites nothing.
			if (input.Count == 0 && subrules.All(s => s.Output.Count == 0))
				throw new GrammarAuthorException($"{label}: empty input and no subrule output (unsupported -- HCLoader.cs:316 drops a rule with neither, so the rule would not project)");

			return new PhonologicalRuleModel
			{
				Id = id,
				Name = (string)el.Element("Name"),
				MultipleApplicationOrder = order,
				Variables = variables,
				Input = input,
				Subrules = subrules,
			};
		}

		private static PhonologicalSubruleModel ParseSubrule(XElement el, string label, List<RuleVariableModel> variables, RuleParseContext ctx)
		{
			RefuseInactive(el, label);
			if (el.Element("PreviousWord") != null || el.Element("NextWord") != null)
				throw new GrammarAuthorException($"{label}: PreviousWord/NextWord is unsupported (a FieldWorks rewrite subrule has no word context, HCLoader.cs:2095-2146)");

			var outputSequence = el.Element("PhoneticOutput")?.Element("PhoneticSequence");
			var output = outputSequence == null ? new List<RuleContextModel>() : ParseSequence(outputSequence, label + " output", variables, ctx, allowOptional: false, keepIds: false);

			RuleTemplateModel left = null, right = null;
			var environment = el.Element("Environment");
			if (environment != null)
			{
				left = ParseSide(environment.Element("LeftEnvironment"), label + " left environment", variables, ctx, isLeft: true);
				right = ParseSide(environment.Element("RightEnvironment"), label + " right environment", variables, ctx, isLeft: false);
			}

			return new PhonologicalSubruleModel
			{
				Output = output,
				Left = left,
				Right = right,
				RequiredPartOfSpeechIds = ParseIdRefs((string)el.Attribute("requiredPartsOfSpeech"), ctx.PartOfSpeechIds, label, "requiredPartsOfSpeech", "PartOfSpeech"),
				RequiredMprFeatureIds = ParseIdRefs((string)el.Attribute("requiredMPRFeatures"), ctx.MprFeatureIds, label, "requiredMPRFeatures", "MorphologicalPhonologicalRuleFeature"),
				ExcludedMprFeatureIds = ParseIdRefs((string)el.Attribute("excludedMPRFeatures"), ctx.MprFeatureIds, label, "excludedMPRFeatures", "MorphologicalPhonologicalRuleFeature"),
			};
		}

		private static RuleTemplateModel ParseSide(XElement side, string label, List<RuleVariableModel> variables, RuleParseContext ctx, bool isLeft)
		{
			var template = side?.Element("PhoneticTemplate");
			if (template == null)
				return null;
			var parsed = ParseTemplate(template, label, variables, ctx, allowOptional: true, keepIds: false);
			// HCLoader reads only a left environment's first context as word-initial and a right one's last as word-final (HCLoader.cs:2125, 2140).
			if (isLeft && parsed.FinalBoundary || !isLeft && parsed.InitialBoundary)
				throw new GrammarAuthorException($"{label}: {(isLeft ? "finalBoundaryCondition" : "initialBoundaryCondition")} is unsupported on this side (HCLoader reads the other anchor only, HCLoader.cs:2125/2140)");
			return parsed.IsEmpty ? null : parsed;
		}

		private static RuleTemplateModel ParseTemplate(XElement template, string label, List<RuleVariableModel> variables, RuleParseContext ctx, bool allowOptional, bool keepIds)
		{
			var sequence = template.Element("PhoneticSequence");
			return new RuleTemplateModel
			{
				InitialBoundary = (string)template.Attribute("initialBoundaryCondition") == "true",
				FinalBoundary = (string)template.Attribute("finalBoundaryCondition") == "true",
				Contexts = sequence == null ? new List<RuleContextModel>() : ParseSequence(sequence, label, variables, ctx, allowOptional, keepIds),
			};
		}

		private static PhonologicalRuleModel ParseMetathesisRule(XElement el, string id, RuleParseContext ctx)
		{
			var label = $"MetathesisRule \"{id}\"";
			var order = (string)el.Attribute("multipleApplicationOrder") ?? "leftToRightIterative";
			if (order != "leftToRightIterative" && order != "rightToLeftIterative")
				throw new GrammarAuthorException($"{label}: multipleApplicationOrder=\"{order}\" is not one of the DTD's values");
			var template = el.Element("StructuralDescription")?.Element("PhoneticTemplate");
			if (template == null)
				throw new GrammarAuthorException($"{label}: no StructuralDescription");
			var structure = ParseTemplate(template, label + " structural description", new List<RuleVariableModel>(), ctx, allowOptional: false, keepIds: true);

			// The switches are named by element id. The two never share a context, and each must be a context the rule holds.
			var leftSwitch = (string)el.Attribute("leftSwitch");
			var rightSwitch = (string)el.Attribute("rightSwitch");
			if (leftSwitch == rightSwitch)
				throw new GrammarAuthorException($"{label}: leftSwitch and rightSwitch both name \"{leftSwitch}\"");
			var leftPosition = PositionOf(structure, leftSwitch, label, "leftSwitch");
			var rightPosition = PositionOf(structure, rightSwitch, label, "rightSwitch");
			if (leftPosition < rightPosition)
				throw new GrammarAuthorException($"{label}: leftSwitch comes before rightSwitch (unsupported -- hc.dll throws on the inverted order)");
			if (leftPosition - rightPosition != 1)
				throw new GrammarAuthorException($"{label}: contexts sit between the switches (unsupported -- hc.dll and Machine load a middle differently)");

			return new PhonologicalRuleModel
			{
				Id = id,
				Name = (string)el.Element("Name"),
				IsMetathesis = true,
				MultipleApplicationOrder = order,
				Structure = structure,
				LeftSwitchPosition = leftPosition,
				RightSwitchPosition = rightPosition,
			};
		}

		private static int PositionOf(RuleTemplateModel structure, string elementId, string label, string attribute)
		{
			var position = structure.Contexts.ToList().FindIndex(c => c.ElementId == elementId);
			if (position < 0)
				throw new GrammarAuthorException($"{label}: {attribute}=\"{elementId}\" does not name a segment, natural-class or boundary context of the structural description");
			return position;
		}

		private static List<RuleVariableModel> ParseVariables(XElement container, string label, RuleParseContext ctx)
		{
			var result = new List<RuleVariableModel>();
			if (container == null)
				return result;
			foreach (var el in container.Elements("VariableFeature"))
			{
				var id = (string)el.Attribute("id");
				var feature = (string)el.Attribute("phonologicalFeature");
				if (result.Any(v => v.Id == id))
					throw new GrammarAuthorException($"{label}: VariableFeature \"{id}\" is declared twice");
				if (!ctx.PhonologicalFeatureIds.Contains(feature))
					throw new GrammarAuthorException($"{label}: VariableFeature \"{id}\" names phonologicalFeature \"{feature}\", which is not a SymbolicFeature");
				if (result.Any(v => v.Name == (string)el.Attribute("name")))
					throw new GrammarAuthorException($"{label}: VariableFeature \"{id}\" repeats the name \"{(string)el.Attribute("name")}\" (unsupported -- Machine binds variables by name)");
				// One constraint per feature (PhonologicalFeatureChooserDlg.cs:132-136).
				if (result.Any(v => v.FeatureId == feature))
					throw new GrammarAuthorException($"{label}: VariableFeature \"{id}\" and \"{result.First(v => v.FeatureId == feature).Id}\" are both on phonologicalFeature \"{feature}\" (unsupported -- FieldWorks holds one constraint per feature per rule)");
				result.Add(new RuleVariableModel { Id = id, Name = (string)el.Attribute("name"), FeatureId = feature });
			}
			return result;
		}

		private static List<RuleContextModel> ParseSequence(XElement sequence, string label, List<RuleVariableModel> variables, RuleParseContext ctx, bool allowOptional, bool keepIds)
		{
			var result = new List<RuleContextModel>();
			foreach (var child in sequence.Elements())
			{
				var context = ParseContext(child, label, variables, ctx, allowOptional, keepIds);
				if (keepIds)
					context.ElementId = (string)child.Attribute("id");
				result.Add(context);
			}
			return result;
		}

		private static RuleContextModel ParseContext(XElement child, string label, List<RuleVariableModel> variables, RuleParseContext ctx, bool allowOptional, bool keepIds)
		{
			switch (child.Name.LocalName)
			{
				case "Segment":
				{
					var segment = (string)child.Attribute("segment");
					if (!ctx.SegmentIds.Contains(segment))
						throw new GrammarAuthorException($"{label}: Segment \"{segment}\" does not name a SegmentDefinition");
					return new RuleContextModel { Kind = RuleContextKind.Segment, SegmentId = segment };
				}
				case "BoundaryMarker":
				{
					var boundary = (string)child.Attribute("boundary");
					if (!ctx.BoundaryRepresentations.TryGetValue(boundary, out var representation))
						throw new GrammarAuthorException($"{label}: BoundaryMarker \"{boundary}\" does not name a BoundaryDefinition");
					if (representation != "+")
						throw new GrammarAuthorException($"{label}: BoundaryMarker \"{boundary}\" is the word boundary \"{representation}\" (unsupported -- HCLoader reads a word boundary only as a rule's first or last context and never as a node, HCLoader.cs:2397-2409; use the template's initialBoundaryCondition/finalBoundaryCondition)");
					return new RuleContextModel { Kind = RuleContextKind.MorphBoundary, BoundaryId = boundary };
				}
				case "SimpleContext":
					return ParseNaturalClassContext(child, label, variables, ctx);
				case "OptionalSegmentSequence":
					return ParseOptional(child, label, variables, ctx, allowOptional);
				default:
					throw new GrammarAuthorException($"{label}: unsupported element <{child.Name.LocalName}> (Segments and nested sequences are unsupported)");
			}
		}

		private static RuleContextModel ParseNaturalClassContext(XElement child, string label, List<RuleVariableModel> variables, RuleParseContext ctx)
		{
			var nc = (string)child.Attribute("naturalClass");
			if (ctx.FeaturelessClassIds.Contains(nc))
				throw new GrammarAuthorException($"{label}: SimpleContext names FeatureNaturalClass \"{nc}\" which declares no features (unsupported -- it is not authored, HCLoader builds its own \"Any\" class, HCLoader.cs:213)");
			if (!ctx.SegmentClassIds.Contains(nc) && !ctx.FeaturedClassIds.Contains(nc))
				throw new GrammarAuthorException($"{label}: SimpleContext names natural class \"{nc}\" which is not a SegmentNaturalClass or a FeatureNaturalClass with features");

			var plus = new List<string>();
			var minus = new List<string>();
			foreach (var alpha in child.Elements("AlphaVariables").Elements("AlphaVariable"))
			{
				var variable = (string)alpha.Attribute("variableFeature");
				if (variables.All(v => v.Id != variable))
					throw new GrammarAuthorException($"{label}: AlphaVariable names VariableFeature \"{variable}\" which the rule does not declare");
				if (plus.Contains(variable) || minus.Contains(variable))
					throw new GrammarAuthorException($"{label}: one SimpleContext carries VariableFeature \"{variable}\" twice (unsupported -- LCM holds one constraint per variable per context)");
				var polarity = (string)alpha.Attribute("polarity") ?? "plus";
				if (polarity != "plus" && polarity != "minus")
					throw new GrammarAuthorException($"{label}: AlphaVariable polarity=\"{polarity}\" is not plus or minus");
				(polarity == "plus" ? plus : minus).Add(variable);
			}
			return new RuleContextModel { Kind = RuleContextKind.NaturalClass, NaturalClassId = nc, PlusVariableIds = plus, MinusVariableIds = minus };
		}

		private static RuleContextModel ParseOptional(XElement child, string label, List<RuleVariableModel> variables, RuleParseContext ctx, bool allowOptional)
		{
			if (!allowOptional)
				throw new GrammarAuthorException($"{label}: OptionalSegmentSequence is unsupported here (LCM holds only simple contexts in a rule's input, output and structural description; an iteration is possible only in an environment)");
			var min = ParseBound((string)child.Attribute("min"), 0, label, "min");
			var max = ParseBound((string)child.Attribute("max"), -1, label, "max");
			if (min < 0 || max < -1 || max == 0 || (max != -1 && max < min))
				throw new GrammarAuthorException($"{label}: OptionalSegmentSequence min=\"{min}\" max=\"{max}\" is not a usable range (unsupported)");
			var members = child.Elements().Select(m => ParseContext(m, label, variables, ctx, allowOptional: false, keepIds: false)).ToList();
			if (members.Count == 0)
				throw new GrammarAuthorException($"{label}: an empty OptionalSegmentSequence (unsupported)");
			if (members.Any(m => m.PlusVariableIds.Count + m.MinusVariableIds.Count > 0))
				throw new GrammarAuthorException($"{label}: an AlphaVariable inside an OptionalSegmentSequence is unsupported (LCM's CollectVars skips iteration members, so HCLoader.cs:2818 throws)");
			return new RuleContextModel { Kind = RuleContextKind.Optional, Min = min, Max = max, Members = members };
		}

		private static int ParseBound(string text, int fallback, string label, string name)
		{
			if (string.IsNullOrEmpty(text))
				return fallback;
			if (!int.TryParse(text, NumberStyles.Integer, CultureInfo.InvariantCulture, out var value))
				throw new GrammarAuthorException($"{label}: OptionalSegmentSequence {name}=\"{text}\" is not an integer");
			return value;
		}

		private static List<string> ParseIdRefs(string value, HashSet<string> known, string label, string attribute, string kind)
		{
			var ids = SplitIds(value);
			foreach (var id in ids)
			{
				if (!known.Contains(id))
					throw new GrammarAuthorException($"{label}: {attribute} names \"{id}\", which is not a {kind}");
			}
			if (ids.Distinct().Count() != ids.Count)
				throw new GrammarAuthorException($"{label}: {attribute} names an id twice");
			return ids;
		}

		private static void RefuseInactive(XElement el, string label)
		{
			if ((string)el.Attribute("isActive") == "no")
				throw new GrammarAuthorException($"{label}: isActive=\"no\" is unsupported (a FieldWorks rule is disabled or enabled whole, and XmlLanguageLoader skips it; the two are not authored)");
		}

		private static List<string> SplitIds(string value) =>
			string.IsNullOrEmpty(value) ? new List<string>() : value.Split((char[])null, StringSplitOptions.RemoveEmptyEntries).ToList();
	}
}
