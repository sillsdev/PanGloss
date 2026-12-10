using System;
using System.Collections.Generic;
using System.Linq;
using System.Xml.Linq;

namespace XampleProjector
{
	/// <summary>
	/// Tests for #1100 slice 5: PhonologicalRuleDefinitions (rewrite rules and metathesis) parsed into models `author` writes as IPhRegularRule and
	/// IPhMetathesisRule, the named refusals for shapes LCM or HCLoader cannot keep, and the structural parity check on the projected HC XML.
	/// Segments and rules are invented.
	/// </summary>
	internal static class PhonologicalRuleTests
	{
		internal static void Run()
		{
			RewriteRuleShapes();
			EnvironmentShapes();
			AlphaVariables();
			Metathesis();
			StratumListing();
			Refusals();
			ParityStructureCheck();
		}

		private const string Features =
			"<PhonologicalFeatureSystem>"
			+ "<SymbolicFeature id=\"fVoi\"><Name>voi</Name><Symbols><Symbol id=\"fVoiP\">+</Symbol><Symbol id=\"fVoiM\">-</Symbol></Symbols></SymbolicFeature>"
			+ "<SymbolicFeature id=\"fPlc\"><Name>plc</Name><Symbols><Symbol id=\"fPlcLab\">labial</Symbol><Symbol id=\"fPlcVel\">velar</Symbol></Symbols></SymbolicFeature>"
			+ "</PhonologicalFeatureSystem>";

		private const string Boundaries =
			"<BoundaryDefinitions><BoundaryDefinition id=\"bMorph\"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>"
			+ "<BoundaryDefinition id=\"bWord\"><Representations><Representation>#</Representation></Representations></BoundaryDefinition></BoundaryDefinitions>";

		private static string Doc(string phonologicalRules, string listed)
		{
			var xml = ParserShapeTests.Grammar(ParserShapeTests.SlotRule("mrPlu", "posN", "", "plu", ParserShapeTests.AnyStem("s1")), phonologicalRules: phonologicalRules, phonologicalRuleIds: listed);
			xml = xml.Replace("</PartsOfSpeech>", "</PartsOfSpeech>" + Features);
			xml = xml.Replace("</SegmentDefinitions></CharacterDefinitionTable>", "</SegmentDefinitions>" + Boundaries + "</CharacterDefinitionTable>");
			return xml.Replace("</NaturalClasses>",
				"<SegmentNaturalClass id=\"ncV\"><Name>V</Name><Segment segment=\"cA\"/><Segment segment=\"cO\"/></SegmentNaturalClass>"
				+ "<FeatureNaturalClass id=\"ncVoiced\"><Name>Voiced</Name><FeatureValue feature=\"fVoi\" symbolValues=\"fVoiP\"/></FeatureNaturalClass></NaturalClasses>");
		}

		private static string Seg(string id, string elementId = null) => $"<Segment {(elementId == null ? "" : $"id=\"{elementId}\" ")}segment=\"{id}\"/>";
		private static string Nc(string id, string alpha = "", string elementId = null)
		{
			var idAttribute = elementId == null ? "" : $"id=\"{elementId}\" ";
			return alpha == ""
				? $"<SimpleContext {idAttribute}naturalClass=\"{id}\"/>"
				: $"<SimpleContext {idAttribute}naturalClass=\"{id}\"><AlphaVariables>{alpha}</AlphaVariables></SimpleContext>";
		}

		private static string Sequence(string children) => $"<PhoneticSequence>{children}</PhoneticSequence>";
		private static string Template(string children, bool initial = false, bool final = false) =>
			$"<PhoneticTemplate{(initial ? " initialBoundaryCondition=\"true\"" : "")}{(final ? " finalBoundaryCondition=\"true\"" : "")}>{Sequence(children)}</PhoneticTemplate>";
		private static string Env(string left, string right) =>
			"<Environment>" + (left == null ? "" : $"<LeftEnvironment>{left}</LeftEnvironment>") + (right == null ? "" : $"<RightEnvironment>{right}</RightEnvironment>") + "</Environment>";
		private static string Subrule(string output, string env = "", string attributes = "") =>
			$"<PhonologicalSubrule{attributes}><PhoneticOutput>{(output == null ? "" : Sequence(output))}</PhoneticOutput>{env}</PhonologicalSubrule>";
		private static string Rule(string id, string input, string subrules, string attributes = "", string variables = "") =>
			$"<PhonologicalRule id=\"{id}\"{attributes}><Name>{id}</Name>{variables}<PhoneticInput>{(input == null ? "" : Sequence(input))}</PhoneticInput><PhonologicalSubrules>{subrules}</PhonologicalSubrules></PhonologicalRule>";

		private static void RewriteRuleShapes()
		{
			// a -> o between t and k, with a second subrule that deletes it word-finally, in the stratum's listed order.
			var rules = Rule("prFirst", Seg("cA"), Subrule(Seg("cO"), Env(Template(Seg("cT")), Template(Seg("cK")))) + Subrule(null, Env(null, Template("", final: true))))
				+ Rule("prSecond", null, Subrule(Seg("cI"), Env(Template(Seg("cT")), null)), " multipleApplicationOrder=\"rightToLeftIterative\"")
				+ Rule("prThird", Nc("ncV"), Subrule(Nc("ncC")), " multipleApplicationOrder=\"simultaneous\"");
			var g = ParserShapeTests.Accept("rules: rewrite rules in listed order", Doc(rules, "prThird prFirst prSecond"));
			if (g == null)
				return;
			ParserShapeTests.Check("rules: listed order, not definition order", g.PhonologicalRules.Select(r => r.Id).SequenceEqual(new[] { "prThird", "prFirst", "prSecond" }));
			var first = g.PhonologicalRules.Single(r => r.Id == "prFirst");
			ParserShapeTests.Check("rules: name, default order, not metathesis", first.Name == "prFirst" && first.MultipleApplicationOrder == "leftToRightIterative" && !first.IsMetathesis);
			ParserShapeTests.Check("rules: input is the segment", first.Input.Count == 1 && first.Input[0].Kind == RuleContextKind.Segment && first.Input[0].SegmentId == "cA");
			ParserShapeTests.Check("rules: two subrules in document order", first.Subrules.Count == 2 && first.Subrules[0].Output[0].SegmentId == "cO" && first.Subrules[1].Output.Count == 0);
			ParserShapeTests.Check("rules: left and right environment of the first subrule", first.Subrules[0].Left.Contexts[0].SegmentId == "cT" && first.Subrules[0].Right.Contexts[0].SegmentId == "cK");
			ParserShapeTests.Check("rules: a deletion's only environment is a final boundary", first.Subrules[1].Left == null && first.Subrules[1].Right.FinalBoundary && first.Subrules[1].Right.Contexts.Count == 0);
			var second = g.PhonologicalRules.Single(r => r.Id == "prSecond");
			ParserShapeTests.Check("rules: epenthesis has empty input, right-to-left order kept", second.Input.Count == 0 && second.MultipleApplicationOrder == "rightToLeftIterative");
			var third = g.PhonologicalRules.Single(r => r.Id == "prThird");
			ParserShapeTests.Check("rules: natural-class input and output, simultaneous kept", third.Input[0].NaturalClassId == "ncV" && third.Subrules[0].Output[0].NaturalClassId == "ncC" && third.MultipleApplicationOrder == "simultaneous");

			var none = ParserShapeTests.Accept("rules: a grammar without rules", ParserShapeTests.Grammar(ParserShapeTests.SlotRule("mrPlu", "posN", "", "plu", ParserShapeTests.AnyStem("s1"))));
			ParserShapeTests.Check("rules: none authored when none declared", none != null && none.PhonologicalRules.Count == 0);

			var withGates = Rule("prGate", Seg("cA"), Subrule(Seg("cO"), "", " requiredPartsOfSpeech=\"posN posV\""));
			var gated = ParserShapeTests.Accept("rules: required parts of speech", Doc(withGates, "prGate"));
			ParserShapeTests.Check("rules: parts of speech kept", gated != null && gated.PhonologicalRules[0].Subrules[0].RequiredPartOfSpeechIds.SequenceEqual(new[] { "posN", "posV" }));
		}

		private static void EnvironmentShapes()
		{
			var optional = "<OptionalSegmentSequence min=\"0\" max=\"2\">" + Seg("cK") + Nc("ncV") + "</OptionalSegmentSequence>";
			var unbounded = "<OptionalSegmentSequence>" + Nc("ncC") + "</OptionalSegmentSequence>";
			var rules = Rule("prEnv", Seg("cA"), Subrule(Seg("cO"), Env(Template(Seg("cT") + optional + "<BoundaryMarker boundary=\"bMorph\"/>", initial: true), Template(unbounded + Seg("cM"), final: true))));
			var g = ParserShapeTests.Accept("env: optional sequences, morph boundary, word anchors", Doc(rules, "prEnv"));
			if (g == null)
				return;
			var subrule = g.PhonologicalRules[0].Subrules[0];
			ParserShapeTests.Check("env: anchors kept", subrule.Left.InitialBoundary && !subrule.Left.FinalBoundary && subrule.Right.FinalBoundary && !subrule.Right.InitialBoundary);
			ParserShapeTests.Check("env: left contexts in order", subrule.Left.Contexts.Select(c => c.Kind).SequenceEqual(new[] { RuleContextKind.Segment, RuleContextKind.Optional, RuleContextKind.MorphBoundary }));
			var opt = subrule.Left.Contexts[1];
			ParserShapeTests.Check("env: optional bounds and members", opt.Min == 0 && opt.Max == 2 && opt.Members.Count == 2 && opt.Members[0].SegmentId == "cK" && opt.Members[1].NaturalClassId == "ncV");
			ParserShapeTests.Check("env: boundary marker names its definition", subrule.Left.Contexts[2].BoundaryId == "bMorph");
			var star = subrule.Right.Contexts[0];
			ParserShapeTests.Check("env: absent min and max default to 0 and unbounded", star.Min == 0 && star.Max == -1);

			var empty = Rule("prEmptyEnv", Seg("cA"), Subrule(Seg("cO"), Env(Template(""), Template(""))));
			var e = ParserShapeTests.Accept("env: empty templates", Doc(empty, "prEmptyEnv"));
			ParserShapeTests.Check("env: an empty template is no environment", e != null && e.PhonologicalRules[0].Subrules[0].Left == null && e.PhonologicalRules[0].Subrules[0].Right == null);
		}

		private static void AlphaVariables()
		{
			var variables = "<VariableFeatures><VariableFeature id=\"vVoi\" name=\"alpha\" phonologicalFeature=\"fVoi\"/></VariableFeatures>";
			var plus = "<AlphaVariable variableFeature=\"vVoi\"/>";
			var minus = "<AlphaVariable variableFeature=\"vVoi\" polarity=\"minus\"/>";
			var rules = Rule("prAgree", Nc("ncV"), Subrule(Nc("ncVoiced", plus), Env(null, Template(Nc("ncC", minus)))), "", variables);
			var g = ParserShapeTests.Accept("alpha: agreeing and disagreeing variable", Doc(rules, "prAgree"));
			if (g == null)
				return;
			var rule = g.PhonologicalRules[0];
			ParserShapeTests.Check("alpha: one variable on its feature", rule.Variables.Count == 1 && rule.Variables[0].Id == "vVoi" && rule.Variables[0].FeatureId == "fVoi");
			ParserShapeTests.Check("alpha: output agrees (plus), environment disagrees (minus)",
				rule.Subrules[0].Output[0].PlusVariableIds.SequenceEqual(new[] { "vVoi" }) && rule.Subrules[0].Right.Contexts[0].MinusVariableIds.SequenceEqual(new[] { "vVoi" }));
		}

		private static void Metathesis()
		{
			// "a t k" with the word-initial anchor: the switches are t and k. The leftSwitch attribute names the context HC calls "r".
			var structure = Template(Seg("cA") + Seg("cT", "sT") + Seg("cK", "sK") + Nc("ncV"), initial: true);
			var rule = $"<MetathesisRule id=\"mtSwap\" leftSwitch=\"sK\" rightSwitch=\"sT\"><Name>swap</Name><StructuralDescription>{structure}</StructuralDescription></MetathesisRule>";
			var g = ParserShapeTests.Accept("meta: switches by element id", Doc(rule, "mtSwap"));
			if (g == null)
				return;
			var model = g.PhonologicalRules[0];
			ParserShapeTests.Check("meta: kind, name, default direction", model.IsMetathesis && model.Name == "swap" && model.MultipleApplicationOrder == "leftToRightIterative");
			ParserShapeTests.Check("meta: switch positions are indices into the contexts", model.LeftSwitchPosition == 2 && model.RightSwitchPosition == 1 && model.Structure.Contexts.Count == 4);
			ParserShapeTests.Check("meta: the anchor is a flag, not a context", model.Structure.InitialBoundary && !model.Structure.FinalBoundary);

			var rtl = rule.Replace("<MetathesisRule id=\"mtSwap\"", "<MetathesisRule id=\"mtSwap\" multipleApplicationOrder=\"rightToLeftIterative\"");
			var r = ParserShapeTests.Accept("meta: right to left", Doc(rtl, "mtSwap"));
			ParserShapeTests.Check("meta: right-to-left kept", r != null && r.PhonologicalRules[0].MultipleApplicationOrder == "rightToLeftIterative");

			ParserShapeTests.RefuseNaming("meta: a switch that names no context", Doc(rule.Replace("leftSwitch=\"sK\"", "leftSwitch=\"sMissing\""), "mtSwap"), "mtSwap", "sMissing");
			ParserShapeTests.RefuseNaming("meta: both switches the same context", Doc(rule.Replace("rightSwitch=\"sT\"", "rightSwitch=\"sK\""), "mtSwap"), "mtSwap", "both name");
			ParserShapeTests.RefuseNaming("meta: simultaneous is not a metathesis order", Doc(rule.Replace("<MetathesisRule id=\"mtSwap\"", "<MetathesisRule id=\"mtSwap\" multipleApplicationOrder=\"simultaneous\""), "mtSwap"), "mtSwap", "simultaneous");
			ParserShapeTests.RefuseNaming("meta: inverted switch order", Doc(rule.Replace("leftSwitch=\"sK\" rightSwitch=\"sT\"", "leftSwitch=\"sT\" rightSwitch=\"sK\""), "mtSwap"), "mtSwap", "inverted");
			ParserShapeTests.RefuseNaming("meta: a context between the switches", Doc(rule.Replace("leftSwitch=\"sK\" rightSwitch=\"sT\"", "leftSwitch=\"sK\" rightSwitch=\"sA\"").Replace(Seg("cA"), Seg("cA", "sA")), "mtSwap"), "mtSwap", "between the switches");
			var optional = Template("<OptionalSegmentSequence>" + Seg("cA") + "</OptionalSegmentSequence>" + Seg("cT", "sT") + Seg("cK", "sK"));
			ParserShapeTests.RefuseNaming("meta: an optional sequence in the description",
				Doc($"<MetathesisRule id=\"mtOpt\" leftSwitch=\"sK\" rightSwitch=\"sT\"><Name>o</Name><StructuralDescription>{optional}</StructuralDescription></MetathesisRule>", "mtOpt"), "mtOpt", "OptionalSegmentSequence");
		}

		private static void StratumListing()
		{
			var a = Rule("prA", Seg("cA"), Subrule(Seg("cO")));
			var b = Rule("prB", Seg("cI"), Subrule(Seg("cU")));
			ParserShapeTests.RefuseNaming("list: a rule the stratum does not list", Doc(a + b, "prA"), "prB", "not listed");
			ParserShapeTests.RefuseNaming("list: no listing at all", Doc(a, null), "prA", "not listed");
			ParserShapeTests.RefuseNaming("list: a rule listed twice", Doc(a, "prA prA"), "prA", "twice");
			ParserShapeTests.RefuseNaming("list: an unknown id", Doc(a, "prA prZ"), "prZ", "not a defined");
			ParserShapeTests.RefuseNaming("list: listing without definitions", ParserShapeTests.Grammar(ParserShapeTests.SlotRule("mrPlu", "posN", "", "plu", ParserShapeTests.AnyStem("s1")), phonologicalRuleIds: "prA"), "prA", "no PhonologicalRuleDefinitions");
			ParserShapeTests.RefuseNaming("list: a rule id shared with a segment", Doc(Rule("cA", Seg("cA"), Subrule(Seg("cO"))), "cA"), "cA", "used by both");
		}

		private static void Refusals()
		{
			string One(string rule, string id = "prX") => Doc(rule, id);
			var variables = "<VariableFeatures><VariableFeature id=\"vVoi\" name=\"alpha\" phonologicalFeature=\"fVoi\"/></VariableFeatures>";

			ParserShapeTests.RefuseNaming("refuse: inactive rule", One(Rule("prX", Seg("cA"), Subrule(Seg("cO")), " isActive=\"no\"")), "prX", "isActive");
			ParserShapeTests.RefuseNaming("refuse: inactive subrule", One(Rule("prX", Seg("cA"), Subrule(Seg("cO"), "", " isActive=\"no\""))), "prX", "isActive");
			ParserShapeTests.RefuseNaming("refuse: a rule with neither input nor output", One(Rule("prX", null, Subrule(null))), "prX", "HCLoader.cs:316");
			ParserShapeTests.RefuseNaming("refuse: PreviousWord", One(Rule("prX", Seg("cA"), "<PhonologicalSubrule><PhoneticOutput>" + Sequence(Seg("cO")) + "</PhoneticOutput><PreviousWord id=\"pw\"><Null id=\"pwn\"/></PreviousWord></PhonologicalSubrule>")), "prX", "PreviousWord");
			ParserShapeTests.RefuseNaming("refuse: word boundary as a node", One(Rule("prX", Seg("cA"), Subrule(Seg("cO"), Env(Template("<BoundaryMarker boundary=\"bWord\"/>"), null)))), "prX", "word boundary");
			ParserShapeTests.RefuseNaming("refuse: optional sequence in the output", One(Rule("prX", Seg("cA"), Subrule("<OptionalSegmentSequence>" + Seg("cO") + "</OptionalSegmentSequence>"))), "prX", "OptionalSegmentSequence");
			ParserShapeTests.RefuseNaming("refuse: optional sequence in the input", One(Rule("prX", "<OptionalSegmentSequence>" + Seg("cA") + "</OptionalSegmentSequence>", Subrule(Seg("cO")))), "prX", "OptionalSegmentSequence");
			ParserShapeTests.RefuseNaming("refuse: featureless natural class", One(Rule("prX", Nc("ncAny"), Subrule(Seg("cO")))), "prX", "ncAny", "declares no features");
			ParserShapeTests.RefuseNaming("refuse: unknown natural class", One(Rule("prX", Nc("ncNope"), Subrule(Seg("cO")))), "prX", "ncNope");
			ParserShapeTests.RefuseNaming("refuse: unknown segment", One(Rule("prX", Seg("cNope"), Subrule(Seg("cO")))), "prX", "cNope");
			ParserShapeTests.RefuseNaming("refuse: unknown required part of speech", One(Rule("prX", Seg("cA"), Subrule(Seg("cO"), "", " requiredPartsOfSpeech=\"posNope\""))), "prX", "posNope");
			ParserShapeTests.RefuseNaming("refuse: unknown MPR feature", One(Rule("prX", Seg("cA"), Subrule(Seg("cO"), "", " excludedMPRFeatures=\"mprNope\""))), "prX", "mprNope");
			ParserShapeTests.RefuseNaming("refuse: Segments element", One(Rule("prX", "<Segments><PhoneticShape>ta</PhoneticShape></Segments>", Subrule(Seg("cO")))), "prX", "Segments");
			ParserShapeTests.RefuseNaming("refuse: an undeclared alpha variable", One(Rule("prX", Nc("ncV"), Subrule(Nc("ncVoiced", "<AlphaVariable variableFeature=\"vVoi\"/>")))), "prX", "vVoi");
			ParserShapeTests.RefuseNaming("refuse: two variables on one feature",
				One(Rule("prX", Nc("ncV"), Subrule(Seg("cO")), "", "<VariableFeatures><VariableFeature id=\"vA\" name=\"a\" phonologicalFeature=\"fVoi\"/><VariableFeature id=\"vB\" name=\"b\" phonologicalFeature=\"fVoi\"/></VariableFeatures>")), "prX", "vB", "per rule");
			ParserShapeTests.RefuseNaming("refuse: a variable on no feature", One(Rule("prX", Nc("ncV"), Subrule(Seg("cO")), "", variables.Replace("fVoi", "fNope"))), "prX", "fNope");
			ParserShapeTests.RefuseNaming("refuse: a context carrying one variable twice",
				One(Rule("prX", Nc("ncV"), Subrule(Nc("ncVoiced", "<AlphaVariable variableFeature=\"vVoi\"/><AlphaVariable variableFeature=\"vVoi\" polarity=\"minus\"/>")), "", variables)), "prX", "twice");
			ParserShapeTests.RefuseNaming("refuse: final anchor on a left environment", One(Rule("prX", Seg("cA"), Subrule(Seg("cO"), Env(Template(Seg("cT"), final: true), null)))), "prX", "finalBoundaryCondition");
			ParserShapeTests.RefuseNaming("refuse: initial anchor on a right environment", One(Rule("prX", Seg("cA"), Subrule(Seg("cO"), Env(null, Template(Seg("cT"), initial: true))))), "prX", "initialBoundaryCondition");
			ParserShapeTests.RefuseNaming("refuse: alpha variable inside an optional sequence",
				One(Rule("prX", Nc("ncV"), Subrule(Seg("cO"), Env(Template(Seg("cT") + "<OptionalSegmentSequence>" + Nc("ncVoiced", "<AlphaVariable variableFeature=\"vVoi\"/>") + "</OptionalSegmentSequence>"), null)), "", variables)), "prX", "inside an OptionalSegmentSequence");
			ParserShapeTests.RefuseNaming("refuse: two variables sharing a name",
				One(Rule("prX", Nc("ncV"), Subrule(Seg("cO")), "", "<VariableFeatures><VariableFeature id=\"vA\" name=\"n\" phonologicalFeature=\"fVoi\"/><VariableFeature id=\"vB\" name=\"n\" phonologicalFeature=\"fPlc\"/></VariableFeatures>")), "prX", "repeats the name");
			ParserShapeTests.RefuseNaming("refuse: a backwards optional range", One(Rule("prX", Seg("cA"), Subrule(Seg("cO"), Env(Template("<OptionalSegmentSequence min=\"3\" max=\"1\">" + Seg("cK") + "</OptionalSegmentSequence>"), null)))), "prX", "min=\"3\"");
		}

		private static void ParityStructureCheck()
		{
			var rules = Rule("prFirst", Seg("cA"), Subrule(Seg("cO")) + Subrule(null))
				+ $"<MetathesisRule id=\"mtSwap\" leftSwitch=\"sK\" rightSwitch=\"sT\"><Name>swap</Name><StructuralDescription>{Template(Seg("cT", "sT") + Seg("cK", "sK"))}</StructuralDescription></MetathesisRule>";
			var g = ParserShapeTests.Accept("parity: grammar", Doc(rules, "prFirst mtSwap"));
			if (g == null)
				return;

			string Produced(string ruleXml, string listed = "prule1 prule2") =>
				"<HermitCrabInput><Language><PhonologicalRuleDefinitions>" + ruleXml + "</PhonologicalRuleDefinitions>"
				+ $"<Strata><Stratum phonologicalRules=\"{listed}\"><Name>Morphology</Name></Stratum></Strata></Language></HermitCrabInput>";
			const string goodRules = "<PhonologicalRule id=\"prule1\"><Name>prFirst</Name><PhonologicalSubrules><PhonologicalSubrule/><PhonologicalSubrule/></PhonologicalSubrules></PhonologicalRule>"
				+ "<MetathesisRule id=\"prule2\" leftSwitch=\"prule2_r\" rightSwitch=\"prule2_l\"><Name>swap</Name></MetathesisRule>";

			bool Passes(string xml, out string message)
			{
				try
				{
					ParityStructure.CheckPhonologicalRules(XDocument.Parse(xml), g, new Dictionary<string, object>());
					message = "";
					return true;
				}
				catch (ParityMismatchException ex)
				{
					message = ex.Message;
					return false;
				}
			}

			ParserShapeTests.Check("parity: produced rules match", Passes(Produced(goodRules), out _));
			ParserShapeTests.Check("parity: a missing rule fails and says how many", !Passes(Produced(goodRules.Substring(0, goodRules.IndexOf("<MetathesisRule", StringComparison.Ordinal)), "prule1"), out var count) && count.Contains("expected 2"));
			ParserShapeTests.Check("parity: swapped order fails", !Passes(Produced(goodRules.Substring(goodRules.IndexOf("<MetathesisRule", StringComparison.Ordinal)) + goodRules.Substring(0, goodRules.IndexOf("<MetathesisRule", StringComparison.Ordinal))), out var order) && order.Contains("prFirst"));
			ParserShapeTests.Check("parity: wrong subrule count fails", !Passes(Produced(goodRules.Replace("<PhonologicalSubrule/><PhonologicalSubrule/>", "<PhonologicalSubrule/>")), out var subrules) && subrules.Contains("expected 2 subrule"));
			ParserShapeTests.Check("parity: a direction the fixture did not ask for fails", !Passes(Produced(goodRules.Replace("<PhonologicalRule id=\"prule1\">", "<PhonologicalRule id=\"prule1\" multipleApplicationOrder=\"simultaneous\">")), out var direction) && direction.Contains("simultaneous"));
			ParserShapeTests.Check("parity: a rule no stratum lists fails", !Passes(Produced(goodRules, "prule1"), out var unlisted) && unlisted.Contains("not listed"));
			var none = ParserShapeTests.Accept("parity: no rules declared", ParserShapeTests.Grammar(ParserShapeTests.SlotRule("mrPlu", "posN", "", "plu", ParserShapeTests.AnyStem("s1"))));
			ParserShapeTests.Check("parity: no rules, none produced", none != null && PassesNone(none, "<HermitCrabInput><Language><Strata><Stratum><Name>Morphology</Name></Stratum></Strata></Language></HermitCrabInput>"));
		}

		private static bool PassesNone(GrammarModel model, string xml)
		{
			try
			{
				ParityStructure.CheckPhonologicalRules(XDocument.Parse(xml), model, new Dictionary<string, object>());
				return true;
			}
			catch (ParityMismatchException)
			{
				return false;
			}
		}
	}
}
