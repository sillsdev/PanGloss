using System;
using System.Linq;

namespace XampleProjector
{
	/// <summary>
	/// Tests for #1100 slice 1: the phonological feature system (SymbolicFeature + Symbol), segments carrying FeatureValues,
	/// and FeatureNaturalClasses carrying them. Every refusal names the construct. Forms and features are invented.
	/// </summary>
	internal static class PhonologicalFeatureTests
	{
		internal static void Run()
		{
			AcceptsFeaturesSegmentsAndClasses();
			RefusesWhatLcmCannotHold();
			SegmentsSharingFeaturesStayDistinct();
		}

		/// <summary>
		/// Two phonemes that share a feature value (same place, different voicing) must stay two segments and keep their own
		/// inserted shapes: HCLoader maps a form to segments by representation (CharacterDefinitionTable.Segment, HCLoader.cs:2597-2600),
		/// never by features, and a two-subrule rule keeps its subrules in fixture order for verify-parity's positional comparison.
		/// </summary>
		private static void SegmentsSharingFeaturesStayDistinct()
		{
			var first = ParserShapeTests.SlotRule("mrTd", "posN", "", "ta", ParserShapeTests.AnyStem("s1"), prefix: true);
			var second = ParserShapeTests.SlotRule("mrOther", "posN", "", "ma", ParserShapeTests.AnyStem("s2"), prefix: true);
			var subrule = FirstSubrule(second);
			var rule = first.Replace("</MorphologicalSubrules>", subrule + "</MorphologicalSubrules>");
			var xml = ParserShapeTests.Grammar(rule).Replace("</PartsOfSpeech>", "</PartsOfSpeech>" + System)
				.Replace("<Representation>t</Representation></Representations>", "<Representation>t</Representation></Representations><FeatureValue feature=\"fVoi\" symbolValues=\"fVoiM\"/><FeatureValue feature=\"fPlc\" symbolValues=\"fPlcLab\"/>")
				.Replace("<Representation>m</Representation></Representations>", "<Representation>m</Representation></Representations><FeatureValue feature=\"fVoi\" symbolValues=\"fVoiP\"/><FeatureValue feature=\"fPlc\" symbolValues=\"fPlcLab\"/>");
			var g = ParserShapeTests.Accept("phon: phonemes sharing place stay distinct", xml);
			if (g == null)
				return;
			var t = g.Phonemes.Single(p => p.Id == "cT");
			var m = g.Phonemes.Single(p => p.Id == "cM");
			ParserShapeTests.Check("phon: shared place value, different voicing", t.FeatureValues[1].SymbolId == m.FeatureValues[1].SymbolId && t.FeatureValues[0].SymbolId != m.FeatureValues[0].SymbolId);
			ParserShapeTests.Check("phon: t and m keep their own representations", t.Representations[0] == "t" && m.Representations[0] == "m");
			var shapes = g.MorphologicalRules["mrTd"].Subrules.Select(sr => sr.InsertShape).ToList();
			ParserShapeTests.Check("phon: subrules keep fixture order and shapes", shapes.SequenceEqual(new[] { "ta", "ma" }));
		}

		private static string FirstSubrule(string ruleXml)
		{
			var start = ruleXml.IndexOf("<MorphologicalSubrule ", StringComparison.Ordinal);
			var end = ruleXml.IndexOf("</MorphologicalSubrule>", StringComparison.Ordinal) + "</MorphologicalSubrule>".Length;
			return ruleXml.Substring(start, end - start);
		}

		private const string System =
			"<PhonologicalFeatureSystem>"
			+ "<SymbolicFeature id=\"fVoi\"><Name>voi</Name><Symbols><Symbol id=\"fVoiP\">+</Symbol><Symbol id=\"fVoiM\">-</Symbol></Symbols></SymbolicFeature>"
			+ "<SymbolicFeature id=\"fPlc\"><Name>plc</Name><Symbols><Symbol id=\"fPlcLab\">labial</Symbol><Symbol id=\"fPlcVel\">velar</Symbol><Symbol id=\"fPlcNone\">none</Symbol></Symbols></SymbolicFeature>"
			+ "</PhonologicalFeatureSystem>";

		private static string Base(string system, string valuesOfK, string featureClass)
		{
			var xml = ParserShapeTests.Grammar(ParserShapeTests.SlotRule("mrPlu", "posN", "", "plu", ParserShapeTests.AnyStem("s1")));
			xml = xml.Replace("</PartsOfSpeech>", "</PartsOfSpeech>" + system);
			// cK carries values; cT carries none (FeaturesOA stays null in LCM, HCLoader.cs:2724).
			xml = xml.Replace("<Representation>k</Representation></Representations>", "<Representation>k</Representation></Representations>" + valuesOfK);
			xml = xml.Replace("</NaturalClasses>", featureClass + "</NaturalClasses>");
			return xml;
		}

		private static void AcceptsFeaturesSegmentsAndClasses()
		{
			var g = ParserShapeTests.Accept("phon: features, valued segment, feature class", Base(System,
				"<FeatureValue feature=\"fVoi\" symbolValues=\"fVoiM\"/><FeatureValue feature=\"fPlc\" symbolValues=\"fPlcVel\"/>",
				"<FeatureNaturalClass id=\"ncVoiced\"><Name>Voiced</Name><FeatureValue feature=\"fVoi\" symbolValues=\"fVoiP\"/></FeatureNaturalClass>"));
			if (g == null)
				return;
			ParserShapeTests.Check("phon: two features in document order", g.PhonologicalFeatures.Select(f => f.Id).SequenceEqual(new[] { "fVoi", "fPlc" }));
			ParserShapeTests.Check("phon: feature name and symbol texts kept", g.PhonologicalFeatures[1].Name == "plc" && g.PhonologicalFeatures[1].Symbols.Select(s => s.Text).SequenceEqual(new[] { "labial", "velar", "none" }));
			var k = g.Phonemes.Single(p => p.Id == "cK");
			ParserShapeTests.Check("phon: segment values kept as (feature, symbol)", k.FeatureValues.Select(v => v.FeatureId + "=" + v.SymbolId).SequenceEqual(new[] { "fVoi=fVoiM", "fPlc=fPlcVel" }));
			ParserShapeTests.Check("phon: segment without values has none", g.Phonemes.Single(p => p.Id == "cT").FeatureValues.Count == 0);
			ParserShapeTests.Check("phon: feature class carries its value", g.FeatureNaturalClasses.Count == 1 && g.FeatureNaturalClasses[0].Id == "ncVoiced" && g.FeatureNaturalClasses[0].FeatureValues[0].SymbolId == "fVoiP");
			ParserShapeTests.Check("phon: featureless Any class is not a feature class", g.FeatureNaturalClasses.All(c => c.Id != "ncAny"));

			var bare = ParserShapeTests.Accept("phon: system without any valued segment", Base(System, "", ""));
			ParserShapeTests.Check("phon: no feature classes without values", bare != null && bare.FeatureNaturalClasses.Count == 0 && bare.PhonologicalFeatures.Count == 2);
		}

		private static void RefusesWhatLcmCannotHold()
		{
			string K(string values) => Base(System, values, "");

			ParserShapeTests.RefuseNaming("phon: segment value names no feature", K("<FeatureValue feature=\"fNope\" symbolValues=\"fVoiP\"/>"), "cK", "fNope");
			ParserShapeTests.RefuseNaming("phon: symbol of another feature", K("<FeatureValue feature=\"fVoi\" symbolValues=\"fPlcVel\"/>"), "fPlcVel", "not a Symbol of that feature");
			ParserShapeTests.RefuseNaming("phon: two symbols for one value", K("<FeatureValue feature=\"fPlc\" symbolValues=\"fPlcLab fPlcVel\"/>"), "fPlc", "2 symbols");
			ParserShapeTests.RefuseNaming("phon: value without symbolValues", K("<FeatureValue feature=\"fVoi\"/>"), "fVoi", "no symbolValues");
			ParserShapeTests.RefuseNaming("phon: nested FeatureValue", K("<FeatureValue feature=\"fVoi\" symbolValues=\"fVoiP\"><FeatureValue feature=\"fPlc\" symbolValues=\"fPlcLab\"/></FeatureValue>"), "nested FeatureValue");
			ParserShapeTests.RefuseNaming("phon: inactive FeatureValue", K("<FeatureValue isActive=\"no\" feature=\"fVoi\" symbolValues=\"fVoiP\"/>"), "isActive");
			ParserShapeTests.RefuseNaming("phon: same feature twice on a segment", K("<FeatureValue feature=\"fVoi\" symbolValues=\"fVoiP\"/><FeatureValue feature=\"fVoi\" symbolValues=\"fVoiM\"/>"), "cK", "given twice");

			ParserShapeTests.RefuseNaming("phon: feature class value names no feature",
				Base(System, "", "<FeatureNaturalClass id=\"ncBad\"><Name>Bad</Name><FeatureValue feature=\"fNope\" symbolValues=\"fVoiP\"/></FeatureNaturalClass>"), "ncBad", "fNope");
			// #1100: the census host's match-anything class declares a cell feature. FieldWorks stores no stem-pattern class
			// (HCLoader builds its own featureless Any, HCLoader.cs:213), so the refusal stays and says why.
			var featuredAny = Base(System, "", "").Replace("<FeatureNaturalClass id=\"ncAny\"><Name>Any</Name></FeatureNaturalClass>",
				"<FeatureNaturalClass id=\"ncAny\"><Name>Any</Name><FeatureValue feature=\"fVoi\" symbolValues=\"fVoiP\"/></FeatureNaturalClass>");
			ParserShapeTests.Check("phon: featured Any probe really carries a feature", featuredAny.Contains("id=\"ncAny\"><Name>Any</Name><FeatureValue"));
			ParserShapeTests.RefuseNaming("phon: featured class as the any-stem pattern", featuredAny, "mrPlu", "ncAny", "declares features", "Why:", "HCLoader.cs:213", "Fix: declare the match-anything class with no FeatureValue");
			ParserShapeTests.RefuseNaming("phon: valued segment but no feature system",
				Base("", "<FeatureValue feature=\"fVoi\" symbolValues=\"fVoiP\"/>", ""), "cK", "does not name a SymbolicFeature");

			ParserShapeTests.RefuseNaming("phon: inactive system", Base(System.Replace("<PhonologicalFeatureSystem>", "<PhonologicalFeatureSystem isActive=\"no\">"), "", ""), "PhonologicalFeatureSystem", "isActive");
			ParserShapeTests.RefuseNaming("phon: inactive feature", Base(System.Replace("<SymbolicFeature id=\"fVoi\">", "<SymbolicFeature id=\"fVoi\" isActive=\"no\">"), "", ""), "fVoi", "isActive");
			ParserShapeTests.RefuseNaming("phon: defaultSymbol", Base(System.Replace("<SymbolicFeature id=\"fVoi\">", "<SymbolicFeature id=\"fVoi\" defaultSymbol=\"fVoiP\">"), "", ""), "fVoi", "defaultSymbol");
			ParserShapeTests.RefuseNaming("phon: ComplexFeature in the system", Base(System.Replace("</PhonologicalFeatureSystem>", "<ComplexFeature id=\"fCx\"><Name>cx</Name></ComplexFeature></PhonologicalFeatureSystem>"), "", ""), "ComplexFeature");
			ParserShapeTests.RefuseNaming("phon: symbol id reused by a segment", Base(System.Replace("id=\"fVoiP\"", "id=\"cK\""), "", ""), "cK", "used by both");
			ParserShapeTests.RefuseNaming("phon: feature with no symbols", Base(System.Replace("<Symbols><Symbol id=\"fVoiP\">+</Symbol><Symbol id=\"fVoiM\">-</Symbol></Symbols>", "<Symbols/>"), "", ""), "fVoi", "no Symbol");
		}
	}
}
