using System;
using System.Collections.Generic;
using System.Linq;
using System.Xml.Linq;

namespace XampleProjector
{
	/// <summary>Tests for #1100 slice 6: MPR feature groups, rules that share a gloss, and a word that makes Machine loop. Forms are invented.</summary>
	internal static class MprGroupAndLoopTests
	{
		internal static void Run()
		{
			MprGroups();
			SharedGlossRulesTraceByEffectiveGloss();
			InfiniteLoopWord();
		}

		private static string WithMpr(string mprXml)
		{
			var xml = ParserShapeTests.Grammar(ParserShapeTests.SlotRule("mrPlu", "posN", "", "plu", ParserShapeTests.AnyStem("s1")));
			return xml.Replace("</PartsOfSpeech>", "</PartsOfSpeech><MorphologicalPhonologicalRuleFeatures>" + mprXml + "</MorphologicalPhonologicalRuleFeatures>");
		}

		private const string Features =
			"<MorphologicalPhonologicalRuleFeature id=\"mprA\">a</MorphologicalPhonologicalRuleFeature>"
			+ "<MorphologicalPhonologicalRuleFeature id=\"mprB\">b</MorphologicalPhonologicalRuleFeature>"
			+ "<MorphologicalPhonologicalRuleFeature id=\"mprC\">c</MorphologicalPhonologicalRuleFeature>";

		private static string Group(string attributes, string features) =>
			$"<MorphologicalPhonologicalRuleFeatureGroup {attributes} features=\"{features}\"><Name>grp</Name></MorphologicalPhonologicalRuleFeatureGroup>";

		private static void MprGroups()
		{
			ParserShapeTests.Accept("mpr group: all + overwrite", WithMpr(Features + Group("matchType=\"all\" outputType=\"overwrite\"", "mprA mprB")));
			ParserShapeTests.Accept("mpr group: all, outputType absent (loads as overwrite)", WithMpr(Features + Group("matchType=\"all\"", "mprA mprB mprC")));
			ParserShapeTests.Accept("mpr groups: two all groups split the features", WithMpr(Features + Group("matchType=\"all\"", "mprA") + Group("matchType=\"all\"", "mprB mprC")));
			ParserShapeTests.Accept("mpr features with no group still accepted", WithMpr(Features));
			ParserShapeTests.RefuseNaming("mpr group: any", WithMpr(Features + Group("matchType=\"any\" outputType=\"overwrite\"", "mprA mprB")), "matchType \"any\"", "HCLoader.cs:181-190");
			ParserShapeTests.RefuseNaming("mpr group: absent matchType loads as any", WithMpr(Features + Group("outputType=\"overwrite\"", "mprA mprB")), "absent", "XmlLanguageLoader.cs:105");
			ParserShapeTests.RefuseNaming("mpr group: append", WithMpr(Features + Group("matchType=\"all\" outputType=\"append\"", "mprA mprB")), "outputType \"append\"");
			ParserShapeTests.RefuseNaming("mpr group: a feature in two groups", WithMpr(Features + Group("matchType=\"all\"", "mprA mprB") + Group("matchType=\"all\"", "mprB mprC")), "mprB", "already in group");
			ParserShapeTests.RefuseNaming("mpr group: unknown feature", WithMpr(Features + Group("matchType=\"all\"", "mprA mprZ")), "mprZ");
			ParserShapeTests.RefuseNaming("mpr group: no features", WithMpr(Features + Group("matchType=\"all\"", "")), "names no features");
		}

		/// <summary>Three rules share the Gloss "pl" and differ in MorphemeId: author writes the Gloss, so verify-parity must trace by it, once per fixture rule.</summary>
		private static void SharedGlossRulesTraceByEffectiveGloss()
		{
			string Rule(string id, string shape) =>
				ParserShapeTests.SlotRule(id, "posN", "", shape, ParserShapeTests.AnyStem("st" + id)).Replace("</MorphologicalRule>", "<Gloss>pl</Gloss></MorphologicalRule>");
			var grammar = ParserShapeTests.Accept("shared gloss: three rules accepted", ParserShapeTests.Grammar(Rule("mrOne", "ki") + Rule("mrTwo", "ki") + Rule("mrThree", "mo")));
			if (grammar == null)
				return;
			XElement HcRule(string id, string insert) =>
				new XElement("MorphologicalRule", new XAttribute("id", id), new XElement("Gloss", "pl"),
					new XElement("MorphologicalSubrules", new XElement("MorphologicalSubrule",
						new XElement("MorphologicalOutput", new XElement("InsertSegments", new XElement("PhoneticShape", insert))))));
			XDocument Hc(params XElement[] rules) =>
				new XDocument(new XElement("HermitCrabInput", new XElement("Language", new XElement("Strata", new XElement("Stratum",
					new XElement("MorphologicalRuleDefinitions", rules))))));
			string Mismatch(XDocument hc)
			{
				try
				{
					ParityStructure.CheckMorphologicalRules(hc, grammar, new Dictionary<string, object>());
					return null;
				}
				catch (ParityMismatchException ex)
				{
					return ex.Message;
				}
			}
			ParserShapeTests.Check("shared gloss: three produced rules trace in any order",
				Mismatch(Hc(HcRule("r1", "+mo"), HcRule("r2", "+ki"), HcRule("r3", "+ki"))) == null);
			var wrongShape = Mismatch(Hc(HcRule("r1", "+ki"), HcRule("r2", "+ki"), HcRule("r3", "+ta")));
			ParserShapeTests.Check("shared gloss: a shape no fixture rule has is reported", wrongShape != null && wrongShape.Contains("InsertSegments"));
			var tooMany = Mismatch(Hc(HcRule("r1", "+ki"), HcRule("r2", "+ki"), HcRule("r3", "+mo"), HcRule("r4", "+mo")));
			ParserShapeTests.Check("shared gloss: more produced rules than fixture rules is a count mismatch", tooMany != null && tooMany.Contains("expected 3 MorphologicalRule"));
			var duplicateOfOne = Mismatch(Hc(HcRule("r1", "+mo"), HcRule("r2", "+mo"), HcRule("r3", "+ki")));
			ParserShapeTests.Check("shared gloss: a fixture rule is claimed once", duplicateOfOne != null && duplicateOfOne.Contains("InsertSegments"));
		}

		/// <summary>Machine's InfiniteLoopException is its own per-word outcome: a FAIL unless the word expects it.</summary>
		private static void InfiniteLoopWord()
		{
			bool Loop(Exception e) => e is TimeoutException;
			ParserShapeTests.Check("loop filter: a plain loop", EngineWordCheck.IsOnly(new TimeoutException(), Loop));
			ParserShapeTests.Check("loop filter: nested loops only", EngineWordCheck.IsOnly(new AggregateException(new TimeoutException(), new AggregateException(new TimeoutException())), Loop));
			ParserShapeTests.Check("loop filter: a loop bundled with a real fault is not a loop", !EngineWordCheck.IsOnly(new AggregateException(new TimeoutException(), new InvalidOperationException()), Loop));
			ParserShapeTests.Check("loop filter: another exception is not a loop", !EngineWordCheck.IsOnly(new InvalidOperationException(), Loop));
			var marker = EngineWordCheck.InfiniteLoopMarker;
			bool Outside(string word) => word == "xqz";
			string Failure(List<(string, int)> words, Func<string, int> parse)
			{
				try
				{
					EngineWordCheck.Run(words, Outside, parse, null, null);
				}
				catch (ParityMismatchException ex)
				{
					return ex.Message;
				}
				return null;
			}
			int Parse(string word) => word == "bubu" ? marker : word.Length == 4 ? 1 : 0;
			var outcome = EngineWordCheck.Run(new List<(string, int)> { ("kita", 1), ("bubu", marker), ("xqz", -1) }, Outside, Parse, null, null);
			ParserShapeTests.Check("infinite-loop: expected and thrown is its own outcome, in the summary",
				outcome.Summary == "1 verified, 1 skipped, 0 resource-limit, 1 infinite-loop"
				&& string.Join(",", outcome.Words.Select(w => w.Key + "=" + w.Value)) == "kita=1,bubu=infinite-loop,xqz=skip");
			var unexpected = Failure(new List<(string, int)> { ("bubu", 1) }, Parse);
			ParserShapeTests.Check("infinite-loop: thrown but not expected FAILS naming the word",
				unexpected != null && unexpected.Contains("\"bubu\"") && unexpected.Contains("InfiniteLoopException"));
			var expectedZero = Failure(new List<(string, int)> { ("bubu", 0) }, Parse);
			ParserShapeTests.Check("infinite-loop: thrown where zero analyses were expected FAILS", expectedZero != null);
			var finished = Failure(new List<(string, int)> { ("kita", marker) }, Parse);
			ParserShapeTests.Check("infinite-loop: expected but the word finished FAILS", finished != null && finished.Contains("expected infinite-loop for \"kita\", got 1 analyses"));
			var skipped = Failure(new List<(string, int)> { ("xqz", marker) }, Parse);
			ParserShapeTests.Check("infinite-loop: a skipped word cannot be expected to loop", skipped != null && skipped.Contains("skipped"));
			ParserShapeTests.Check("infinite-loop: without any loop the summary is unchanged",
				EngineWordCheck.Run(new List<(string, int)> { ("kita", 1) }, Outside, Parse, null, null).Summary == "1 verified, 0 skipped, 0 resource-limit");
		}
	}
}
