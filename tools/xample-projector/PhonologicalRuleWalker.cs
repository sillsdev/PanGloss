using System;
using System.Collections.Generic;
using System.Linq;
using System.Xml.Linq;

namespace XampleProjector
{
	/// <summary>
	/// Reads every phonological rule of an HC XML document (the fixture's grammar.xml or the one HCLoader's language was written to) into
	/// comparable text, one entry per part of a rule: input, and per subrule its output, left and right environment (anchors and contexts),
	/// required parts of speech and MPR features; for a metathesis rule its structural description and the positions of its two switches.
	/// The writer numbers every id itself (XmlLanguageWriter.cs:440, 517), so no id is compared: a segment is its set of representations, a
	/// boundary its representations, a natural class the set of segments it matches, a variable its feature name. Both documents go through
	/// this one reader, so only a real difference in what a rule says can differ.
	/// </summary>
	internal static class PhonologicalRuleWalker
	{
		internal sealed class RuleDescription
		{
			internal string Id;
			internal string Name;
			internal string Kind;
			internal List<KeyValuePair<string, string>> Parts = new List<KeyValuePair<string, string>>();
		}

		internal static List<RuleDescription> Describe(XDocument doc)
		{
			var language = doc.Root.Element("Language");
			var index = new Index(language);
			var rules = language.Element("PhonologicalRuleDefinitions")?.Elements() ?? Enumerable.Empty<XElement>();
			return rules.Select(rule => DescribeRule(rule, index)).ToList();
		}

		/// <summary>The first difference between the fixture's rules and the projected ones, naming rule, subrule and part; null when none.</summary>
		internal static string FirstDifference(XDocument fixtureDoc, XDocument projectedDoc)
		{
			var fixture = Describe(fixtureDoc);
			var projected = Describe(projectedDoc);
			if (fixture.Count != projected.Count)
				return $"expected {fixture.Count} phonological rule(s), found {projected.Count}";
			for (var i = 0; i < fixture.Count; i++)
			{
				var expected = fixture[i];
				var actual = projected[i];
				var expectedParts = expected.Parts.ToDictionary(p => p.Key, p => p.Value);
				var actualParts = actual.Parts.ToDictionary(p => p.Key, p => p.Value);
				foreach (var part in expected.Parts.Select(p => p.Key).Concat(actual.Parts.Select(p => p.Key)).Distinct())
				{
					expectedParts.TryGetValue(part, out var want);
					actualParts.TryGetValue(part, out var got);
					if (want != got)
						return $"{actual.Kind} \"{actual.Name}\" (fixture \"{expected.Id}\") {part}: expected {want ?? "(absent)"}, found {got ?? "(absent)"}";
				}
			}
			return null;
		}

		private static RuleDescription DescribeRule(XElement rule, Index index)
		{
			var description = new RuleDescription { Id = (string)rule.Attribute("id"), Name = (string)rule.Element("Name"), Kind = rule.Name.LocalName };
			var variables = new Variables();
			foreach (var v in rule.Element("VariableFeatures")?.Elements("VariableFeature") ?? Enumerable.Empty<XElement>())
			{
				var variableId = (string)v.Attribute("id");
				if (variables.Features.ContainsKey(variableId))
					throw new ParityMismatchException($"{rule.Name.LocalName} \"{description.Name}\": VariableFeature id \"{variableId}\" is declared twice");
				variables.Features[variableId] = index.FeatureName((string)v.Attribute("phonologicalFeature"));
			}
			void Add(string part, string value) => description.Parts.Add(new KeyValuePair<string, string>(part, value));

			if (rule.Name.LocalName == "MetathesisRule")
			{
				var template = rule.Element("StructuralDescription")?.Element("PhoneticTemplate");
				Add("structural description", Template(template, variables, index));
				var elements = template?.Element("PhoneticSequence")?.Elements().ToList() ?? new List<XElement>();
				Add("leftSwitch position", SwitchPosition(rule, elements, "leftSwitch", description.Name));
				Add("rightSwitch position", SwitchPosition(rule, elements, "rightSwitch", description.Name));
				return description;
			}

			Add("input", Sequence(rule.Element("PhoneticInput")?.Element("PhoneticSequence"), variables, index));
			var subrules = rule.Element("PhonologicalSubrules")?.Elements("PhonologicalSubrule").ToList() ?? new List<XElement>();
			for (var i = 0; i < subrules.Count; i++)
			{
				var subrule = subrules[i];
				var at = $"subrule {i}";
				Add($"{at} requiredPartsOfSpeech", Names(subrule.Attribute("requiredPartsOfSpeech"), index.PartOfSpeech));
				Add($"{at} requiredMPRFeatures", Names(subrule.Attribute("requiredMPRFeatures"), index.MprFeature));
				Add($"{at} excludedMPRFeatures", Names(subrule.Attribute("excludedMPRFeatures"), index.MprFeature));
				Add($"{at} output", Sequence(subrule.Element("PhoneticOutput")?.Element("PhoneticSequence"), variables, index));
				var environment = subrule.Element("Environment");
				Add($"{at} left environment", Template(environment?.Element("LeftEnvironment")?.Element("PhoneticTemplate"), variables, index));
				Add($"{at} right environment", Template(environment?.Element("RightEnvironment")?.Element("PhoneticTemplate"), variables, index));
				Add($"{at} previous word", Word(subrule.Element("PreviousWord"), variables, index));
				Add($"{at} next word", Word(subrule.Element("NextWord"), variables, index));
			}
			return description;
		}

		private static string SwitchPosition(XElement rule, List<XElement> elements, string attribute, string ruleName)
		{
			var id = (string)rule.Attribute(attribute);
			var matches = elements.Where(e => (string)e.Attribute("id") == id).ToList();
			if (matches.Count != 1)
				throw new ParityMismatchException($"MetathesisRule \"{ruleName}\": {attribute} \"{id}\" names {matches.Count} elements of the structural description, expected exactly one");
			return elements.IndexOf(matches[0]).ToString();
		}

		/// <summary>
		/// A rule's variables by binding, not by name: the first one a rule uses is v0, the next v1, so a rule that reuses one variable differs
		/// from one that uses two, however the writer names them. A variable keeps its feature.
		/// </summary>
		private sealed class Variables
		{
			internal readonly Dictionary<string, string> Features = new Dictionary<string, string>();
			private readonly List<string> _order = new List<string>();

			internal string Canonical(string id)
			{
				if (id == null || !Features.TryGetValue(id, out var feature))
					throw new ParityMismatchException($"AlphaVariable names variableFeature \"{id}\", which the rule does not declare");
				if (!_order.Contains(id))
					_order.Add(id);
				return "v" + _order.IndexOf(id) + ":" + feature;
			}
		}

		private static string Word(XElement word, Variables variables, Index index) =>
			word == null ? "none" : word.Element("Null") != null ? "null" : Template(word.Element("PhoneticTemplate"), variables, index);

		private static string Names(XAttribute attribute, Func<string, string> name) =>
			"{" + string.Join(",", ((string)attribute ?? "").Split((char[])null, StringSplitOptions.RemoveEmptyEntries).Select(name).OrderBy(n => n, StringComparer.Ordinal)) + "}";

		/// <summary>An absent template and an empty one say the same thing, so both read as "[]".</summary>
		private static string Template(XElement template, Variables variables, Index index)
		{
			var initial = (string)template?.Attribute("initialBoundaryCondition") == "true" ? "^" : "";
			var final = (string)template?.Attribute("finalBoundaryCondition") == "true" ? "$" : "";
			return $"[{initial}{Sequence(template?.Element("PhoneticSequence"), variables, index)}{final}]";
		}

		private static string Sequence(XElement sequence, Variables variables, Index index) =>
			string.Join(" ", (sequence?.Elements() ?? Enumerable.Empty<XElement>()).Select(node => Node(node, variables, index)));

		private static string Node(XElement node, Variables variables, Index index)
		{
			switch (node.Name.LocalName)
			{
				case "Segment":
					return "seg:" + index.Segment((string)node.Attribute("segment"));
				case "Segments":
					return "shape:" + ParityStructure.Nfc((string)node.Element("PhoneticShape"));
				case "BoundaryMarker":
					return "bdry:" + index.Boundary((string)node.Attribute("boundary"));
				case "SimpleContext":
				{
					var alphas = node.Element("AlphaVariables")?.Elements("AlphaVariable")
						.Select(a => ((string)a.Attribute("polarity") == "minus" ? "-" : "+") + variables.Canonical((string)a.Attribute("variableFeature"))).ToList() ?? new List<string>();
					return "class:" + index.NaturalClass((string)node.Attribute("naturalClass")) + (alphas.Count == 0 ? "" : "<" + string.Join(",", alphas) + ">");
				}
				case "OptionalSegmentSequence":
					return $"opt{{{(string)node.Attribute("min") ?? "0"},{(string)node.Attribute("max") ?? "-1"}}}(" + string.Join(" ", node.Elements().Select(m => Node(m, variables, index))) + ")";
				default:
					throw new ParityMismatchException($"unsupported node <{node.Name.LocalName}> in a phonological rule; the comparison cannot read it");
			}
		}

		/// <summary>Resolves the ids of one HC XML document to what they stand for.</summary>
		private sealed class Index
		{
			private readonly Dictionary<string, string> _segments = new Dictionary<string, string>();
			private readonly Dictionary<string, string> _boundaries = new Dictionary<string, string>();
			private readonly Dictionary<string, string> _features = new Dictionary<string, string>();
			private readonly Dictionary<string, string> _symbols = new Dictionary<string, string>();
			private readonly Dictionary<string, string> _partsOfSpeech = new Dictionary<string, string>();
			private readonly Dictionary<string, string> _mprFeatures = new Dictionary<string, string>();
			private readonly Dictionary<string, string> _classes = new Dictionary<string, string>();
			private readonly Dictionary<string, Dictionary<string, HashSet<string>>> _segmentValues = new Dictionary<string, Dictionary<string, HashSet<string>>>();

			internal Index(XElement language)
			{
				foreach (var feature in language.Element("PhonologicalFeatureSystem")?.Elements("SymbolicFeature") ?? Enumerable.Empty<XElement>())
				{
					Put(_features, (string)feature.Attribute("id"), ParityStructure.Nfc((string)feature.Element("Name")), "feature");
					foreach (var symbol in feature.Element("Symbols")?.Elements("Symbol") ?? Enumerable.Empty<XElement>())
						Put(_symbols, (string)symbol.Attribute("id"), ParityStructure.Nfc((string)symbol), "symbol");
				}
				foreach (var pos in language.Element("PartsOfSpeech")?.Descendants("PartOfSpeech") ?? Enumerable.Empty<XElement>())
					Put(_partsOfSpeech, (string)pos.Attribute("id"), ParityStructure.Nfc((string)pos.Element("Name")), "part of speech");
				foreach (var mpr in language.Element("MorphologicalPhonologicalRuleFeatures")?.Elements("MorphologicalPhonologicalRuleFeature") ?? Enumerable.Empty<XElement>())
					Put(_mprFeatures, (string)mpr.Attribute("id"), ParityStructure.Nfc(((string)mpr).Trim()), "MPR feature");
				// Phonological rules read the one character table every stratum shares.
				foreach (var table in language.Elements("CharacterDefinitionTable"))
				{
					foreach (var segment in table.Element("SegmentDefinitions")?.Elements("SegmentDefinition") ?? Enumerable.Empty<XElement>())
					{
						var id = (string)segment.Attribute("id");
						Put(_segments, id, Reps(segment), "segment");
						_segmentValues[id] = FeatureValues(segment);
					}
					foreach (var boundary in table.Element("BoundaryDefinitions")?.Elements("BoundaryDefinition") ?? Enumerable.Empty<XElement>())
						Put(_boundaries, (string)boundary.Attribute("id"), Reps(boundary), "boundary");
				}
				foreach (var nc in language.Element("NaturalClasses")?.Elements() ?? Enumerable.Empty<XElement>())
					Put(_classes, (string)nc.Attribute("id"), Members(nc), "natural class");
			}

			private static string Reps(XElement definition) =>
				string.Join("/", definition.Element("Representations").Elements("Representation").Select(r => ParityStructure.Nfc((string)r)));

			private Dictionary<string, HashSet<string>> FeatureValues(XElement owner)
			{
				var values = new Dictionary<string, HashSet<string>>();
				foreach (var fv in owner.Elements("FeatureValue"))
				{
					var feature = FeatureName((string)fv.Attribute("feature"));
					var symbols = ((string)fv.Attribute("symbolValues") ?? "").Split((char[])null, StringSplitOptions.RemoveEmptyEntries).Select(Symbol);
					values[feature] = new HashSet<string>(symbols);
				}
				return values;
			}

			/// <summary>The segments a class matches: those it lists, or those whose value for every feature it names lies within the class's values (an empty one matches all).</summary>
			private string Members(XElement nc)
			{
				IEnumerable<string> ids;
				if (nc.Name.LocalName == "SegmentNaturalClass")
				{
					var listed = ((string)nc.Attribute("segments") ?? "").Split(',').Select(s => s.Trim()).Where(s => s.Length > 0);
					ids = listed.Concat(nc.Elements("Segment").Select(s => (string)s.Attribute("segment")));
				}
				else
				{
					var required = FeatureValues(nc);
					ids = _segmentValues.Where(kv => required.All(r => kv.Value.TryGetValue(r.Key, out var has) && has.Count > 0 && has.IsSubsetOf(r.Value))).Select(kv => kv.Key);
				}
				var members = ids.Select(Segment).Distinct().OrderBy(s => s, StringComparer.Ordinal).ToList();
				if (members.Count > 0)
					return "{" + string.Join(",", members) + "}";
				// A class that matches nothing says nothing about which segments it meant, so it keeps what it was declared with.
				var declared = nc.Name.LocalName == "SegmentNaturalClass" ? "segments" : string.Join(";", FeatureValues(nc).OrderBy(kv => kv.Key, StringComparer.Ordinal).Select(kv => kv.Key + "=" + string.Join("", kv.Value.OrderBy(v => v, StringComparer.Ordinal))));
				return "{}(" + declared + ")";
			}

			internal string Segment(string id) => Lookup(_segments, id, "segment");
			internal string Boundary(string id) => Lookup(_boundaries, id, "boundary");
			internal string NaturalClass(string id) => Lookup(_classes, id, "class");
			internal string FeatureName(string id) => Lookup(_features, id, "feature");
			internal string PartOfSpeech(string id) => Lookup(_partsOfSpeech, id, "pos");
			internal string MprFeature(string id) => Lookup(_mprFeatures, id, "mpr");
			private string Symbol(string id) => Lookup(_symbols, id, "symbol");

			private static string Lookup(Dictionary<string, string> map, string id, string kind)
			{
				if (id == null || !map.TryGetValue(id, out var value))
					throw new ParityMismatchException($"a phonological rule names {kind} id \"{id}\", which the document does not define");
				return value;
			}

			private static void Put(Dictionary<string, string> map, string id, string value, string kind)
			{
				if (id == null || map.ContainsKey(id))
					throw new ParityMismatchException($"{kind} id \"{id}\" is missing or declared twice");
				map[id] = value;
			}
		}
	}
}
