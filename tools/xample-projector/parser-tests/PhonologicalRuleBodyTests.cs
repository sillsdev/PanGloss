using System;
using System.Linq;
using System.Xml.Linq;

namespace XampleProjector
{
	/// <summary>The deep phonological-rule comparison of verify-parity: the same rule under different ids passes, and each part that differs fails naming the rule and subrule. Forms are invented.</summary>
	internal static class PhonologicalRuleBodyTests
	{
		internal static void Run()
		{
			var baseline = Doc();
			// The writer renumbers every id, names a class by its abbreviation, and writes a class by its segments rather than its features: none of that is a difference.
			Same("rule bodies: renumbered ids, renamed classes, class written as its segments",
				baseline, Doc(p: "z", classVowelAsSegments: true));

			Differs("rule bodies: output segment", Doc(output: "<Segment segment=\"{p}sB\"/>"), "subrule 0 output", "PhonologicalRule \"r1\"");
			Differs("rule bodies: input", Doc(input: "<Segment segment=\"{p}sB\"/>"), "input", "r1");
			Differs("rule bodies: left context", Doc(left: "<Segment segment=\"{p}sB\"/>"), "subrule 0 left environment", "r1");
			Differs("rule bodies: right context", Doc(right: "<SimpleContext naturalClass=\"{p}ncC\"/>"), "subrule 0 right environment", "r1");
			Differs("rule bodies: right context dropped", Doc(right: ""), "subrule 0 right environment", "r1");
			Differs("rule bodies: initial anchor", Doc(leftAnchor: " initialBoundaryCondition=\"true\""), "subrule 0 left environment", "r1");
			Differs("rule bodies: final anchor", Doc(rightAnchor: " finalBoundaryCondition=\"true\""), "subrule 0 right environment", "r1");
			Differs("rule bodies: morph boundary in the left context", Doc(left: "<BoundaryMarker boundary=\"{p}bPlus\"/><Segment segment=\"{p}sA\"/>"), "subrule 0 left environment", "r1");
			Differs("rule bodies: second subrule's output", Doc(secondOutput: "<Segment segment=\"{p}sB\"/>"), "subrule 1 output", "r1");
			Differs("rule bodies: natural class members", Doc(classVowelAsSegments: true, vowelMembers: "sA"), "subrule 0", "r1");
			Differs("rule bodies: alpha variable polarity", Doc(alphaPolarity: " polarity=\"minus\""), "subrule 0 right environment", "r1");
			Differs("rule bodies: optional range", Doc(optionalMax: "2"), "subrule 0 left environment", "r1");
			Differs("rule bodies: required part of speech", Doc(requiredPos: " requiredPartsOfSpeech=\"{p}posV\""), "requiredPartsOfSpeech", "subrule 0");
			Differs("rule bodies: required MPR feature", Doc(requiredMpr: " requiredMPRFeatures=\"{p}mprB\""), "requiredMPRFeatures", "subrule 0");
			Differs("rule bodies: metathesis switch position", Doc(leftSwitch: "meta2"), "leftSwitch position", "MetathesisRule \"m1\"");
			Differs("rule bodies: metathesis structure", Doc(metaSecond: "sB"), "structural description", "m1");

			// Representation order, boundary text, shapes, switches, variable binding and the empty class are all part of a rule's meaning.
			Differs("rule bodies: segment representations reordered", Doc(tShape: "<Representation>t</Representation><Representation>T</Representation>"), "r1");
			Differs("rule bodies: boundary text", Doc(boundaryRep: "="), "subrule 0 left environment", "r1");
			Differs("rule bodies: right switch", Doc(rightSwitch: "meta0"), "rightSwitch position", "m1");
			const string TwoSame = "<SimpleContext naturalClass=\"{p}ncV\"><AlphaVariables><AlphaVariable variableFeature=\"{p}var1\"/></AlphaVariables></SimpleContext><SimpleContext naturalClass=\"{p}ncV\"><AlphaVariables><AlphaVariable variableFeature=\"{p}var1\"/></AlphaVariables></SimpleContext>";
			const string TwoDifferent = "<SimpleContext naturalClass=\"{p}ncV\"><AlphaVariables><AlphaVariable variableFeature=\"{p}var1\"/></AlphaVariables></SimpleContext><SimpleContext naturalClass=\"{p}ncV\"><AlphaVariables><AlphaVariable variableFeature=\"{p}var2\"/></AlphaVariables></SimpleContext>";
			Differs("rule bodies: one variable reused against two variables", Doc(right: TwoSame), Doc(right: TwoDifferent), "subrule 0 right environment");
			Same("rule bodies: variables renamed but bound the same way", Doc(right: TwoDifferent), Doc(p: "q", right: TwoDifferent));
			Differs("rule bodies: Segments against a Segment", Doc(output: "<Segments><PhoneticShape>k</PhoneticShape></Segments>"), "subrule 0 output", "r1");
			Differs("rule bodies: a class matching nothing against another", Doc(classVowelAsSegments: true, vowelMembers: ""), "subrule 0", "r1");
			Throws("rule bodies: unknown node", Doc(output: "<Mystery foo=\"1\"/>"), "unsupported node <Mystery>");
			Throws("rule bodies: dangling segment id", Doc(output: "<Segment segment=\"nope\"/>"), "\"nope\"");
			Throws("rule bodies: dangling alpha variable", Doc(right: "<SimpleContext naturalClass=\"{p}ncV\"><AlphaVariables><AlphaVariable variableFeature=\"zzz\"/></AlphaVariables></SimpleContext>"), "\"zzz\"");
			Throws("rule bodies: missing switch id", Doc(leftSwitch: "gone"), "\"gone\"");
			Throws("rule bodies: duplicate segment id", XDocument.Parse(Doc().ToString().Replace("id=\"sK\"", "id=\"sA\"")), "declared twice");
			var report = new System.Collections.Generic.Dictionary<string, object>();
			ParityStructure.CheckPhonologicalRuleBodies(baseline, Doc(p: "q"), report);
			ParserShapeTests.Check("rule bodies: the check reports how many parts it compared", report.ContainsKey("phonologicalRuleBodiesCompared") && (int)report["phonologicalRuleBodiesCompared"] > 8);
		}

		private static void Same(string label, XDocument fixture, XDocument projected) =>
			ParserShapeTests.Check(label, PhonologicalRuleWalker.FirstDifference(fixture, projected) == null);

		private static void Throws(string label, XDocument projected, string fragment)
		{
			try
			{
				PhonologicalRuleWalker.FirstDifference(Doc(), projected);
				ParserShapeTests.Fail($"{label}: expected a mismatch");
			}
			catch (ParityMismatchException ex)
			{
				ParserShapeTests.Check($"{label}: fails naming {fragment}", ex.Message.Contains(fragment));
			}
		}

		private static void Differs(string label, XDocument projected, params string[] fragments) => Differs(label, Doc(), projected, fragments);

		private static void Differs(string label, XDocument fixture, XDocument projected, params string[] fragments)
		{
			var difference = PhonologicalRuleWalker.FirstDifference(fixture, projected);
			if (difference == null)
			{
				ParserShapeTests.Fail($"{label}: expected a difference");
				return;
			}
			foreach (var fragment in fragments)
				ParserShapeTests.Check($"{label}: names \"{fragment}\"", difference.Contains(fragment));
			try
			{
				ParityStructure.CheckPhonologicalRuleBodies(fixture, projected, new System.Collections.Generic.Dictionary<string, object>());
				ParserShapeTests.Fail($"{label}: the check did not fail");
			}
			catch (ParityMismatchException)
			{
				ParserShapeTests.Check($"{label}: the check fails", true);
			}
		}

		/// <summary>One language with a feature system, a table, two classes, a regular rule of two subrules and a metathesis rule. <paramref name="p"/> prefixes every id.</summary>
		private static XDocument Doc(string p = "", bool classVowelAsSegments = false, string vowelMembers = "sA sB",
			string input = "<Segment segment=\"{p}sA\"/>", string output = "<Segment segment=\"{p}sK\"/>", string left = "<Segment segment=\"{p}sA\"/>",
			string right = "<SimpleContext naturalClass=\"{p}ncV\"><AlphaVariables><AlphaVariable variableFeature=\"{p}var1\"{alpha}/></AlphaVariables></SimpleContext>",
			string leftAnchor = "", string rightAnchor = "", string secondOutput = "<Segment segment=\"{p}sT\"/>", string alphaPolarity = "", string optionalMax = "1",
			string requiredPos = "", string requiredMpr = "", string leftSwitch = "meta1", string metaSecond = "sT", string rightSwitch = "meta2", string boundaryRep = "+", string tShape = "<Representation>T</Representation><Representation>t</Representation>")
		{
			string F(string text) => text.Replace("{p}", p).Replace("{alpha}", alphaPolarity);
			var vowel = classVowelAsSegments
				? $"<SegmentNaturalClass id=\"{p}ncV\"><Name>Vowel</Name>{string.Concat(vowelMembers.Split(new[] { (char)32 }, StringSplitOptions.RemoveEmptyEntries).Select(m => F($"<Segment segment=\"{{p}}{m}\"/>")))}</SegmentNaturalClass>"
				: $"<FeatureNaturalClass id=\"{p}ncV\"><Name>V</Name><FeatureValue feature=\"{p}fVoc\" symbolValues=\"{p}symPlus\"/></FeatureNaturalClass>";
			var optional = F($"<OptionalSegmentSequence min=\"0\" max=\"{optionalMax}\"><BoundaryMarker boundary=\"{{p}}bPlus\"/></OptionalSegmentSequence>");
			var xml = F($@"<HermitCrabInput><Language><Name>x</Name>
<PartsOfSpeech><PartOfSpeech id=""{{p}}posN""><Name>n</Name></PartOfSpeech><PartOfSpeech id=""{{p}}posV""><Name>v</Name></PartOfSpeech></PartsOfSpeech>
<PhonologicalFeatureSystem><SymbolicFeature id=""{{p}}fVoc""><Name>voc</Name><Symbols><Symbol id=""{{p}}symPlus"">+</Symbol><Symbol id=""{{p}}symMinus"">-</Symbol></Symbols></SymbolicFeature></PhonologicalFeatureSystem>
<MorphologicalPhonologicalRuleFeatures><MorphologicalPhonologicalRuleFeature id=""{{p}}mprA"">a</MorphologicalPhonologicalRuleFeature><MorphologicalPhonologicalRuleFeature id=""{{p}}mprB"">b</MorphologicalPhonologicalRuleFeature></MorphologicalPhonologicalRuleFeatures>
<CharacterDefinitionTable id=""{{p}}tbl""><Name>t</Name><SegmentDefinitions>
<SegmentDefinition id=""{{p}}sA""><Representations><Representation>a</Representation></Representations><FeatureValue feature=""{{p}}fVoc"" symbolValues=""{{p}}symPlus""/></SegmentDefinition>
<SegmentDefinition id=""{{p}}sB""><Representations><Representation>i</Representation></Representations><FeatureValue feature=""{{p}}fVoc"" symbolValues=""{{p}}symPlus""/></SegmentDefinition>
<SegmentDefinition id=""{{p}}sK""><Representations><Representation>k</Representation></Representations><FeatureValue feature=""{{p}}fVoc"" symbolValues=""{{p}}symMinus""/></SegmentDefinition>
<SegmentDefinition id=""{{p}}sT""><Representations>{tShape}</Representations><FeatureValue feature=""{{p}}fVoc"" symbolValues=""{{p}}symMinus""/></SegmentDefinition>
</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id=""{{p}}bPlus""><Representations><Representation>{boundaryRep}</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>
<NaturalClasses>{vowel}<SegmentNaturalClass id=""{{p}}ncC""><Name>C</Name><Segment segment=""{{p}}sK""/><Segment segment=""{{p}}sT""/></SegmentNaturalClass></NaturalClasses>
<PhonologicalRuleDefinitions>
<PhonologicalRule id=""{{p}}prule1""><Name>r1</Name><VariableFeatures><VariableFeature id=""{{p}}var1"" name=""alpha"" phonologicalFeature=""{{p}}fVoc""/><VariableFeature id=""{{p}}var2"" name=""beta"" phonologicalFeature=""{{p}}fVoc""/></VariableFeatures>
<PhoneticInput><PhoneticSequence>{input}</PhoneticSequence></PhoneticInput>
<PhonologicalSubrules>
<PhonologicalSubrule{requiredPos}{requiredMpr}><PhoneticOutput><PhoneticSequence>{output}</PhoneticSequence></PhoneticOutput>
<Environment><LeftEnvironment><PhoneticTemplate{leftAnchor}><PhoneticSequence>{optional}{left}</PhoneticSequence></PhoneticTemplate></LeftEnvironment>{(right == "" ? "" : $"<RightEnvironment><PhoneticTemplate{rightAnchor}><PhoneticSequence>{right}</PhoneticSequence></PhoneticTemplate></RightEnvironment>")}</Environment></PhonologicalSubrule>
<PhonologicalSubrule><PhoneticOutput><PhoneticSequence>{secondOutput}</PhoneticSequence></PhoneticOutput></PhonologicalSubrule>
</PhonologicalSubrules></PhonologicalRule>
<MetathesisRule id=""{{p}}prule2"" leftSwitch=""{{p}}{leftSwitch}"" rightSwitch=""{{p}}{rightSwitch}""><Name>m1</Name><StructuralDescription><PhoneticTemplate><PhoneticSequence>
<Segment id=""{{p}}meta0"" segment=""{{p}}sA""/><Segment id=""{{p}}meta1"" segment=""{{p}}sK""/><Segment id=""{{p}}meta2"" segment=""{{p}}{metaSecond}""/></PhoneticSequence></PhoneticTemplate></StructuralDescription></MetathesisRule>
</PhonologicalRuleDefinitions></Language></HermitCrabInput>");
			return XDocument.Parse(xml);
		}
	}
}
