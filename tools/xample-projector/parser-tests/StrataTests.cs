using System;
using System.Collections.Generic;
using System.Linq;
using System.Xml.Linq;

namespace XampleProjector
{
	/// <summary>Stratum lists the author step takes (the default Morphology, Clitics, Surface trio HCLoader builds) and the ones it refuses by name. Forms are invented.</summary>
	internal static class StrataTests
	{

		internal static void Run()
		{
			var rules = ParserShapeTests.SlotRule("mrPlu", "posN", "", "plu", ParserShapeTests.AnyStem("sx"));

			ParserShapeTests.Accept("strata: empty trailing Surface", ParserShapeTests.Grammar(rules, clitics: Surface("t1")));
			var trio = ParserShapeTests.Accept("strata: Morphology followed by an empty Surface", ParserShapeTests.Grammar(rules, mainName: "Morphology", clitics: Surface("t1", "Surface")));
			ParserShapeTests.Check("strata: the Surface stratum adds no rule", trio != null && trio.MorphologicalRules.Count == 1);
			ParserShapeTests.Accept("strata: merged-cell Surface_suffix", ParserShapeTests.Grammar(rules, clitics: Surface("t1", "Surface_zz")));
			ParserShapeTests.Accept("strata: Surface may restate unordered", ParserShapeTests.Grammar(rules, clitics: Surface("t1", "Surface", " morphologicalRuleOrder=\"unordered\"")));

			ParserShapeTests.RefuseNaming("strata: Surface on another table", ParserShapeTests.Grammar(rules, clitics: Surface("t2")), "Surface", "characterDefinitionTable", "HCLoader.cs:240-246");
			ParserShapeTests.RefuseNaming("strata: Surface lists morphological rules", ParserShapeTests.Grammar(rules, clitics: Surface("t1", "Surface", " morphologicalRules=\"mrPlu\"")), "Surface", "morphologicalRules");
			ParserShapeTests.RefuseNaming("strata: Surface lists phonological rules", ParserShapeTests.Grammar(rules, clitics: Surface("t1", "Surface", " phonologicalRules=\"pr1\"")), "Surface", "phonologicalRules");
			ParserShapeTests.RefuseNaming("strata: Surface is cyclic", ParserShapeTests.Grammar(rules, clitics: Surface("t1", "Surface", " cyclicity=\"cyclic\"")), "Surface", "cyclic");
			ParserShapeTests.RefuseNaming("strata: Surface holds an entry", ParserShapeTests.Grammar(rules, clitics: Surface("t1", "Surface", "", "<LexicalEntries><LexicalEntry id=\"eZ\" partOfSpeech=\"posN\"><Allomorphs><Allomorph id=\"aZ\"><PhoneticShape>ku</PhoneticShape></Allomorph></Allomorphs></LexicalEntry></LexicalEntries>")), "Surface", "LexicalEntries");
			ParserShapeTests.RefuseNaming("strata: inactive Surface", ParserShapeTests.Grammar(rules, clitics: Surface("t1", "Surface", " isActive=\"no\"")), "Surface", "isActive");

			var Boundaries = "</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id=\"bPlus\"><Representations><Representation>+</Representation></Representations></BoundaryDefinition>"
				+ "<BoundaryDefinition id=\"bNull\"><Representations><Representation>^0</Representation><Representation>*0</Representation><Representation>&amp;0</Representation><Representation>\u2205</Representation></Representations></BoundaryDefinition>"
				+ "<BoundaryDefinition id=\"bDot\"><Representations><Representation>.</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>";
			var withOwn = ParserShapeTests.Accept("boundaries: HCLoader's own null and dot boundaries are not authored", ParserShapeTests.Grammar(rules).Replace("</SegmentDefinitions></CharacterDefinitionTable>", Boundaries));
			ParserShapeTests.Check("boundaries: only the morph boundary is kept", withOwn != null && withOwn.BoundaryMarkers.Select(m => m.Representation).SequenceEqual(new[] { "+" }));
			ParserShapeTests.Refuse("boundaries: a user boundary of another shape", ParserShapeTests.Grammar(rules).Replace("</SegmentDefinitions></CharacterDefinitionTable>", "</SegmentDefinitions><BoundaryDefinitions><BoundaryDefinition id=\"bX\"><Representations><Representation>=</Representation></Representations></BoundaryDefinition></BoundaryDefinitions></CharacterDefinitionTable>"));

			var phonRules = Rule("p1") + Rule("p2");
			ProjectedStrata(ParserShapeTests.Accept("strata parity: grammar", ParserShapeTests.Grammar(rules)),
				ParserShapeTests.Accept("strata parity: grammar with two phonological rules", ParserShapeTests.Grammar(rules, phonologicalRules: phonRules, phonologicalRuleIds: "p1 p2")));

			ParserShapeTests.RefuseNaming("boundaries: a rule naming HCLoader's own null boundary", ParserShapeTests.Grammar(rules, phonologicalRules: Rule("p1", "<BoundaryMarker boundary=\"bNull\"/>")).Replace("</SegmentDefinitions></CharacterDefinitionTable>", Boundaries), "bNull", "does not name a BoundaryDefinition");

			var custom = ParserShapeTests.Refuse("strata: a middle stratum", ParserShapeTests.Grammar(rules, mainName: "Morphology", clitics: Surface("t1", "Late") + Surface("t1")));
			ParserShapeTests.Check("strata: a middle stratum is named with the ParserParameters mechanism", custom.Contains("\"Late\"") && custom.Contains("ParserParameters HC/Strata string") && custom.Contains("HCLoader.cs:376-486"));
			var tables = ParserShapeTests.Refuse("strata: two tables", ParserShapeTests.Grammar(rules, clitics: Surface("t2", "Later")));
			ParserShapeTests.Check("strata: differing tables are named", tables.Contains("different character definition tables"));
			var cyclic = ParserShapeTests.Refuse("strata: cyclic custom stratum", ParserShapeTests.Grammar(rules, clitics: Surface("t1", "Later", " cyclicity=\"cyclic\"")));
			ParserShapeTests.Check("strata: cyclicity is named", cyclic.Contains("cyclic"));
		}

		private static void ProjectedStrata(GrammarModel grammar, GrammarModel twoRules)
		{
			var definitions = new string[0];
			XDocument Hc(params XElement[] strata) => new XDocument(new XElement("HermitCrabInput", new XElement("Language", new XElement("PhonologicalRuleDefinitions",
				definitions.Select(id => new XElement("PhonologicalRule", new XAttribute("id", id)))), new XElement("Strata", strata))));
			XElement Stratum(string name, string table = "tbl", string phon = null, bool content = false, string order = "unordered", params object[] more) =>
				new XElement("Stratum", new object[] { new XAttribute("characterDefinitionTable", table), new XElement("Name", name) }
					.Concat(order != null && name != "Surface" ? new object[] { new XAttribute("morphologicalRuleOrder", order) } : new object[0])
					.Concat(phon != null ? new object[] { new XAttribute("phonologicalRules", phon) } : new object[0])
					.Concat(content ? new object[] { new XElement("MorphologicalRuleDefinitions", new XElement("MorphologicalRule")), new XElement("LexicalEntries", new XElement("LexicalEntry")) } : new object[0])
					.Concat(more));
			XElement Morph(string phon = null, bool content = true, string order = "unordered") => Stratum("Morphology", phon: phon, content: content, order: order);
			var report = new Dictionary<string, object>();

			ParityStructure.CheckStrata(Hc(Morph(), Stratum("Clitics"), Stratum("Surface")), grammar, new Dictionary<string, object>());
			definitions = new[] { "p1", "p2" };
			ParityStructure.CheckStrata(Hc(Morph("p1 p2"), Stratum("Clitics"), Stratum("Surface")), twoRules, report);
			ParserShapeTests.Check("strata parity: the default trio passes", report.ContainsKey("strata"));
			Mismatch("strata parity: rule list permuted", () => ParityStructure.CheckStrata(Hc(Morph("p2 p1"), Stratum("Clitics"), Stratum("Surface")), twoRules, report), "definitions' order");
			Mismatch("strata parity: rule list wrong id", () => ParityStructure.CheckStrata(Hc(Morph("p1 p9"), Stratum("Clitics"), Stratum("Surface")), twoRules, report), "definitions' order");
			Mismatch("strata parity: rule list short", () => ParityStructure.CheckStrata(Hc(Morph("p1"), Stratum("Clitics"), Stratum("Surface")), twoRules, report), "definitions' order");
			Mismatch("strata parity: Morphology not unordered", () => ParityStructure.CheckStrata(Hc(Morph("p1 p2", order: "ordered"), Stratum("Clitics"), Stratum("Surface")), twoRules, report), "morphologicalRuleOrder");
			Mismatch("strata parity: Clitics order absent", () => ParityStructure.CheckStrata(Hc(Morph("p1 p2"), Stratum("Clitics", order: null), Stratum("Surface")), twoRules, report), "morphologicalRuleOrder");
			Mismatch("strata parity: rule and entry in the wrong stratum", () => ParityStructure.CheckStrata(Hc(Morph("p1 p2", content: false), Stratum("Clitics", content: true), Stratum("Surface")), twoRules, report), "split");
			Mismatch("strata parity: a fourth stratum", () => ParityStructure.CheckStrata(Hc(Morph("p1 p2"), Stratum("Late"), Stratum("Clitics"), Stratum("Surface")), twoRules, report), "Late");
			Mismatch("strata parity: Clitics before Morphology", () => ParityStructure.CheckStrata(Hc(Stratum("Clitics"), Morph("p1 p2"), Stratum("Surface")), twoRules, report), "in that order");
			Mismatch("strata parity: a second table", () => ParityStructure.CheckStrata(Hc(Morph("p1 p2"), Stratum("Clitics", "tbl2"), Stratum("Surface")), twoRules, report), "2 character definition tables");
			Mismatch("strata parity: a rule in Surface", () => ParityStructure.CheckStrata(Hc(Morph("p1 p2"), Stratum("Clitics"),
				Stratum("Surface", "tbl", content: true)), twoRules, report), "Surface");
			Mismatch("strata parity: a phonological rule on Clitics", () => ParityStructure.CheckStrata(Hc(Morph("p1 p2"), Stratum("Clitics", phon: "p1"), Stratum("Surface")), twoRules, report), "lists");
		}

		private static void Mismatch(string label, Action act, string fragment)
		{
			try
			{
				act();
			}
			catch (ParityMismatchException ex)
			{
				ParserShapeTests.Check($"{label}: names \"{fragment}\"", ex.Message.Contains(fragment));
				return;
			}
			ParserShapeTests.Fail($"{label}: expected a mismatch");
		}

		private static string Rule(string id, string input = "<Segment segment=\"cA\"/>") =>
			$"<PhonologicalRule id=\"{id}\"><Name>{id}</Name><PhoneticInput><PhoneticSequence>{input}</PhoneticSequence></PhoneticInput>"
			+ "<PhonologicalSubrules><PhonologicalSubrule><PhoneticOutput><PhoneticSequence><Segment segment=\"cK\"/></PhoneticSequence></PhoneticOutput></PhonologicalSubrule></PhonologicalSubrules></PhonologicalRule>";

		private static string Surface(string table, string name = "Surface", string attributes = "", string children = "") =>
			$"<Stratum characterDefinitionTable=\"{table}\"{attributes}><Name>{name}</Name>{children}</Stratum>";
	}
}
