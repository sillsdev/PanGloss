using System;
using System.Collections.Generic;
using System.Linq;
using System.Xml.Linq;

namespace XampleProjector
{
	/// <summary>
	/// Fixtures with several strata: what the parser keeps of each stratum, the named refusals for what FieldWorks cannot hold, the HC/Strata groups
	/// StrataLayout plans from FieldWorks names, and the verify-parity check of the projected strata. Every form, rule and name is invented.
	/// </summary>
	internal static class StrataLayoutTests
	{
		internal static void Run()
		{
			var slot = ParserShapeTests.SlotRule("mrPlu", "posN", "", "plu", ParserShapeTests.AnyStem("s1"));
			var phon = StrataTests.Rule("p1") + StrataTests.Rule("p2");

			// ---- the parser keeps each stratum's members ----
			var grammar = ParserShapeTests.Accept("layout: two strata with a derivational rule, an entry and a phonological rule in the second", Layered(slot, Late()));
			if (grammar != null)
			{
				ParserShapeTests.Check("layout: two strata in order", grammar.Strata.Select(st => st.Name).SequenceEqual(new[] { "Main", "Late" }));
				ParserShapeTests.Check("layout: first stratum keeps its entry, template and phonological rule",
					grammar.Strata[0].EntryIds.SequenceEqual(new[] { "eMoki" }) && grammar.Strata[0].TemplateNames.SequenceEqual(new[] { "tmpl" }) && grammar.Strata[0].PhonologicalRuleIds.SequenceEqual(new[] { "p1" }));
				ParserShapeTests.Check("layout: second stratum keeps its derivational rule, entry and phonological rule",
					grammar.Strata[1].DerivationalRuleIds.SequenceEqual(new[] { "mrD" }) && grammar.Strata[1].EntryIds.SequenceEqual(new[] { "eKa" }) && grammar.Strata[1].PhonologicalRuleIds.SequenceEqual(new[] { "p2" }));
				ParserShapeTests.Check("layout: a rule listed by the second stratum is derivational", grammar.MorphologicalRules["mrD"].IsDerivational && !grammar.MorphologicalRules["mrPlu"].IsDerivational);
				ParserShapeTests.Check("layout: phonological rules come back stratum by stratum", grammar.PhonologicalRules.Select(r => r.Id).SequenceEqual(new[] { "p1", "p2" }));
				ParserShapeTests.Check("layout: two strata are layered, one is not", StrataLayout.IsLayered(grammar)
					&& !StrataLayout.IsLayered(ParserShapeTests.Accept("layout: one stratum", ParserShapeTests.Grammar(slot))));
				Plan(grammar);
				Parity(grammar);
				try
				{
					StrataLayout.RefuseUntilHcLoaderKeepsStratum(grammar);
					ParserShapeTests.Fail("layout: a layered fixture is refused until HCLoader keeps the Stratum of moved items");
				}
				catch (GrammarAuthorException ex)
				{
					ParserShapeTests.Check("layout: the refusal names the strata and the loader defect",
						ex.Message.Contains("Main, Late") && ex.Message.Contains("MoveMatchingItems") && ex.Message.Contains("HCLoader.cs:509-521") && ex.Message.Contains("Stratum = null"));
				}
				StrataLayout.RefuseUntilHcLoaderKeepsStratum(ParserShapeTests.Accept("layout: one stratum is not refused", ParserShapeTests.Grammar(slot)));
			}

			// ---- the strata probes of build.ps1 are well-formed XML and parse ----
			var dir = AppContext.BaseDirectory;
			while (dir != null && !System.IO.Directory.Exists(System.IO.Path.Combine(dir, "testdata")))
				dir = System.IO.Path.GetDirectoryName(dir);
			foreach (var probe in new[] { "strata-probe.grammar.xml", "strata-clitics-probe.grammar.xml" })
			{
				try
				{
					var probeGrammar = GrammarParser.Parse(System.Xml.Linq.XDocument.Load(System.IO.Path.Combine(dir ?? ".", "testdata", probe), System.Xml.Linq.LoadOptions.None));
					ParserShapeTests.Check($"probe {probe}: parses as layered", StrataLayout.IsLayered(probeGrammar));
				}
				catch (Exception ex)
				{
					ParserShapeTests.Fail($"probe {probe}: {ex.Message}");
				}
			}

			// ---- the strata after the first may sit before Clitics, and a Clitics stratum still ends the list ----
			var withClitics = ParserShapeTests.Accept("layout: a custom stratum then Clitics then Surface",
				Layered(slot, Late(), clitics: StrataTests.Surface("t1", "Clitics", " morphologicalRules=\"mrEn\"", CliticContent()) + StrataTests.Surface("t1")));
			ParserShapeTests.Check("layout: Clitics is not one of the strata", withClitics != null && withClitics.Strata.Count == 2 && withClitics.MorphologicalRules["mrEn"].IsClitic && withClitics.LexicalEntries.Any(e => e.InCliticsStratum));

			// ---- named refusals ----
			ParserShapeTests.RefuseNaming("layout: a rule listed by two strata", Layered(slot, Late(), firstListed: "mrD"), "mrD", "2 strata", "one stratum");
			ParserShapeTests.RefuseNaming("layout: an unslotted rule no stratum lists", Layered(slot, Late(listed: "")), "mrD", "not listed in any Stratum");
			ParserShapeTests.RefuseNaming("layout: a phonological rule no stratum lists", Layered(slot, Late(phon: null)), "p2", "not listed in any Stratum@phonologicalRules");
			ParserShapeTests.RefuseNaming("layout: a phonological rule listed twice across strata", Layered(slot, Late(phon: "p1 p2")), "p1", "twice");
			ParserShapeTests.RefuseNaming("layout: a stratum with its own rule order", Layered(slot, Late(order: "linear")), "Late", "morphologicalRuleOrder=\"linear\"", "unordered");
			ParserShapeTests.RefuseNaming("layout: a cyclic stratum", Layered(slot, Late(attributes: " cyclicity=\"cyclic\"")), "Late", "cyclic");
			ParserShapeTests.RefuseNaming("layout: an inactive stratum", Layered(slot, Late(attributes: " isActive=\"no\"")), "Late", "isActive");
			ParserShapeTests.RefuseNaming("layout: a stratum on another table", Layered(slot, Late(table: "t2")), "different character definition tables");
			ParserShapeTests.RefuseNaming("layout: Clitics before another stratum", Layered(slot, StrataTests.Surface("t1", "Clitics", " morphologicalRules=\"mrEn\"", CliticContent()) + Late()), "Clitics", "last");
		}

		/// <summary>A grammar with the first stratum "Main" (one slot rule, one template, one entry, one phonological rule) and the strata that follow it.</summary>
		private static string Layered(string slotRule, string later, string clitics = "", string firstListed = null)
		{
			var xml = ParserShapeTests.Grammar(slotRule, later + clitics, phonologicalRules: StrataTests.Rule("p1") + StrataTests.Rule("p2"), phonologicalRuleIds: "p1");
			if (firstListed != null)
				xml = xml.Replace("phonologicalRules=\"p1\"", $"phonologicalRules=\"p1\" morphologicalRules=\"{firstListed}\"");
			return xml;
		}

		/// <summary>A second stratum holding a derivational rule (n to v, form "ka"), one entry "ka" and, by default, the phonological rule p2.</summary>
		private static string Late(string name = "Late", string attributes = "", string listed = "mrD", string phon = "p2", string table = "t1", string order = "unordered")
		{
			var rule = ParserShapeTests.SlotRule("mrD", "posN", " outputPartOfSpeech=\"posV\"", "ka", ParserShapeTests.AnyStem("sD"));
			return $"<Stratum characterDefinitionTable=\"{table}\" morphologicalRuleOrder=\"{order}\"{(listed == "" ? "" : $" morphologicalRules=\"{listed}\"")}{(phon == null ? "" : $" phonologicalRules=\"{phon}\"")}{attributes}><Name>{name}</Name>"
				+ $"<MorphologicalRuleDefinitions>{rule}</MorphologicalRuleDefinitions>"
				+ "<LexicalEntries><LexicalEntry id=\"eKa\" partOfSpeech=\"posN\"><Allomorphs><Allomorph id=\"aKa\"><PhoneticShape>kuka</PhoneticShape></Allomorph></Allomorphs><MorphemeId>KAE</MorphemeId></LexicalEntry></LexicalEntries></Stratum>";
		}

		private static string CliticContent() =>
			"<MorphologicalRuleDefinitions><MorphologicalRule id=\"mrEn\"><Name>mrEn</Name><MorphologicalSubrules><MorphologicalSubrule id=\"subEn\"><MorphologicalInput>" + ParserShapeTests.AnyStem("sEn") + "</MorphologicalInput>"
			+ "<MorphologicalOutput><CopyFromInput index=\"sEn\"/><InsertSegments><PhoneticShape>ku</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>EN</MorphemeId></MorphologicalRule></MorphologicalRuleDefinitions>"
			+ "<LexicalEntries><LexicalEntry id=\"eKu\" partOfSpeech=\"posN\"><Allomorphs><Allomorph id=\"aKu\"><PhoneticShape>ku</PhoneticShape></Allomorph></Allomorphs><MorphemeId>KU</MorphemeId></LexicalEntry></LexicalEntries>";

		// ---- the HC/Strata groups ----

		private static void Plan(GrammarModel grammar)
		{
			var entries = new Dictionary<string, string> { ["eMoki"] = "moki", ["eKa"] = "kuka" };
			var rules = new Dictionary<string, string> { ["mrD"] = "-ka" };
			var phonNames = new Dictionary<string, string> { ["p1"] = "p1", ["p2"] = "p2" };
			var templates = new Dictionary<string, string> { ["tmpl"] = "tmpl" };
			var groups = StrataLayout.Plan(grammar, entries, rules, phonNames, templates);
			ParserShapeTests.Check("plan: one group per stratum, phonological rules, entries, rules, templates by FieldWorks name",
				groups.Count == 2 && groups[0].SequenceEqual(new[] { "p1", "moki", "tmpl" }) && groups[1].SequenceEqual(new[] { "p2", "kuka", "-ka" }));
			ParserShapeTests.Check("plan: the string is parenthesised groups, comma separated", StrataLayout.ToStrataString(groups) == "(p1, moki, tmpl), (p2, kuka, -ka)");

			string Refusal(string label, Dictionary<string, string> e, Dictionary<string, string> r)
			{
				try
				{
					StrataLayout.Plan(grammar, e, r, phonNames, templates);
				}
				catch (GrammarAuthorException ex)
				{
					ParserShapeTests.Check($"plan: {label} (refused)", true);
					return ex.Message;
				}
				ParserShapeTests.Fail($"plan: {label}: expected a refusal");
				return "";
			}
			// Phonological rule and template names are the ones read back from the project, not the fixture text: a name LibLCM stores in another
			// normalization form (NFD "pre\u0301" for the fixture's NFC "pr\u00e9") is what HCLoader compares, so that is what the group must carry.
			var nfc = "pr\u00e9"; var nfd = "pre\u0301";
			var stored = StrataLayout.Plan(grammar, entries, rules, new Dictionary<string, string> { ["p1"] = nfd, ["p2"] = "p2" }, new Dictionary<string, string> { ["tmpl"] = "t\u00e9mpl".Normalize(System.Text.NormalizationForm.FormD) });
			ParserShapeTests.Check("plan: phonological rule and template names are the stored form, not the fixture text",
				stored[0][0] == nfd && stored[0][0] != nfc && stored[0][2] == "te\u0301mpl");
			var nfdClash = Refusal("a later rule whose name equals the first stratum's phonological rule name", entries, With(rules, "mrD", "p1"));
			ParserShapeTests.Check("plan: a clash is judged on the stored names", nfdClash.Contains("\"p1\""));
			Dictionary<string, string> With(Dictionary<string, string> d, string key, string value) => new Dictionary<string, string>(d) { [key] = value };

			var clash = Refusal("an entry and a rule of one name in different strata", entries, With(rules, "mrD", "moki"));
			ParserShapeTests.Check("plan: the clash names both items and both strata", clash.Contains("\"eMoki\"") && clash.Contains("\"mrD\"") && clash.Contains("\"Main\"") && clash.Contains("\"Late\"") && clash.Contains("MoveRule"));
			ParserShapeTests.Check("plan: a name shared with a phonological rule of another stratum is refused", Refusal("entry named like a later phonological rule", With(entries, "eMoki", "p2"), rules).Contains("\"p2\""));
			ParserShapeTests.Check("plan: a name shared with a template of another stratum is refused", Refusal("rule named like the first template", entries, With(rules, "mrD", "tmpl")).Contains("\"tmpl\""));
			ParserShapeTests.Check("plan: a reserved name is refused", Refusal("entry named Morphology", With(entries, "eMoki", "Morphology"), rules).Contains("built-in stratum"));
			ParserShapeTests.Check("plan: a comma is refused", Refusal("entry named with a comma", With(entries, "eMoki", "a,b"), rules).Contains("comma or parenthesis"));
			ParserShapeTests.Check("plan: a parenthesis is refused", Refusal("entry named with a parenthesis", With(entries, "eMoki", "a(b"), rules).Contains("comma or parenthesis"));
			ParserShapeTests.Check("plan: an untrimmed name is refused", Refusal("entry named with a trailing space", With(entries, "eMoki", "moki "), rules).Contains("trimmed"));
			ParserShapeTests.Check("plan: an empty name is refused", Refusal("entry with no name", With(entries, "eMoki", ""), rules).Contains("eMoki"));

			// Clitics: an entry or rule that stays in Clitics is moved out of it by a stratum item of the same name, so it is refused.
			var cliticGrammar = ParserShapeTests.Accept("plan: a grammar with a Clitics stratum",
				Layered(ParserShapeTests.SlotRule("mrPlu", "posN", "", "plu", ParserShapeTests.AnyStem("s1")), Late(), clitics: StrataTests.Surface("t1", "Clitics", " morphologicalRules=\"mrEn\"", CliticContent()) + StrataTests.Surface("t1")));
			if (cliticGrammar != null)
			{
				var cEntries = new Dictionary<string, string>(entries) { ["eKu"] = "ku" };
				var cRules = new Dictionary<string, string>(rules) { ["mrEn"] = "=ku" };
				var cGroups = StrataLayout.Plan(cliticGrammar, cEntries, cRules, phonNames, templates);
				ParserShapeTests.Check("plan: Clitics items are not in any group", cGroups.Count == 2 && !cGroups.SelectMany(g => g).Contains("ku") && !cGroups.SelectMany(g => g).Contains("=ku"));
				foreach (var (label, e, r) in new[] { ("an enclitic entry named like a stratum rule", cEntries, With(cRules, "mrD", "ku")), ("an enclitic rule named like a stratum entry", cEntries, With(cRules, "mrEn", "moki")) })
				{
					try
					{
						StrataLayout.Plan(cliticGrammar, e, r, phonNames, templates);
						ParserShapeTests.Fail($"plan: {label}: expected a refusal");
					}
					catch (GrammarAuthorException ex)
					{
						ParserShapeTests.Check($"plan: {label} (refused, names Clitics)", ex.Message.Contains("Clitics") && ex.Message.Contains("MoveRule"));
					}
				}
			}

			// Items of one name in one stratum are fine: they all move together to where the fixture put them.
			var shared = StrataLayout.Plan(grammar, With(entries, "eMoki", "p1"), rules, phonNames, templates);
			ParserShapeTests.Check("plan: an entry and a phonological rule of one name in one stratum move together", shared[0].SequenceEqual(new[] { "p1", "tmpl" }));
		}

		// ---- verify-parity of the projected strata ----

		private static void Parity(GrammarModel grammar)
		{
			XElement Phon(string id, string name) => new XElement("PhonologicalRule", new XAttribute("id", id), new XElement("Name", name));
			XElement Rule(string id, string gloss) => new XElement("MorphologicalRule", new XAttribute("id", id), new XElement("Name", "x"), new XElement("Gloss", gloss));
			XElement Entry(string shape) => new XElement("LexicalEntry", new XElement("Allomorphs", new XElement("Allomorph", new XElement("PhoneticShape", shape))));
			XElement Stratum(string name, string phon, XElement[] rules, XElement[] entries, string[] templates, string order = "unordered", string table = "tbl")
			{
				var element = new XElement("Stratum", new XAttribute("characterDefinitionTable", table), new XElement("Name", name));
				if (order != null)
					element.Add(new XAttribute("morphologicalRuleOrder", order));
				if (phon != null)
					element.Add(new XAttribute("phonologicalRules", phon));
				if (rules.Length > 0)
					element.Add(new XElement("MorphologicalRuleDefinitions", rules));
				if (templates.Length > 0)
					element.Add(new XElement("AffixTemplates", templates.Select(t => new XElement("AffixTemplate", new XElement("Name", t)))));
				if (entries.Length > 0)
					element.Add(new XElement("LexicalEntries", entries));
				return element;
			}
			XDocument Hc(params XElement[] strata) => new XDocument(new XElement("HermitCrabInput", new XElement("Language",
				new XElement("PhonologicalRuleDefinitions", Phon("pr1", "p1"), Phon("pr2", "p2")), new XElement("Strata", strata))));
			var none = new XElement[0];
			XElement First(string phon = "pr1", string gloss = "MRPLU", string shape = "moki", string template = "tmpl", string order = "unordered", string table = "tbl") =>
				Stratum("moki", phon, new[] { Rule("r1", gloss) }, new[] { Entry(shape) }, new[] { template }, order, table);
			XElement Second(string phon = "pr2", string gloss = "MRD", string shape = "kuka") => Stratum("-ka", phon, new[] { Rule("r2", gloss) }, new[] { Entry(shape) }, new string[0]);

			var report = new Dictionary<string, object>();
			ParityStructure.CheckStrata(Hc(First(), Second()), grammar, report);
			ParserShapeTests.Check("layout parity: the fixture's two strata pass", (int)report["stratumCount"] == 2);

			void Mismatch(string label, XDocument hc, params string[] fragments)
			{
				try
				{
					ParityStructure.CheckStrata(hc, grammar, new Dictionary<string, object>());
				}
				catch (ParityMismatchException ex)
				{
					ParserShapeTests.Check($"layout parity: {label}: names {string.Join(", ", fragments)}", fragments.All(ex.Message.Contains));
					return;
				}
				ParserShapeTests.Fail($"layout parity: {label}: expected a mismatch");
			}
			Mismatch("a leftover Morphology stratum", Hc(Stratum("Morphology", null, none, none, new string[0]), First(), Second()), "expected 2 fixture stratum", "found 3");
			Mismatch("the strata merged into one", Hc(Stratum("moki", "pr1 pr2", new[] { Rule("r1", "MRPLU"), Rule("r2", "MRD") }, new[] { Entry("moki"), Entry("kuka") }, new[] { "tmpl" })), "expected 2 fixture stratum", "found 1");
			Mismatch("a phonological rule in the wrong stratum", Hc(First("pr2"), Second("pr1")), "stratum 1", "[p2]", "[p1]");
			Mismatch("a missing phonological rule", Hc(First(null), Second()), "stratum 1", "phonological rules");
			Mismatch("an entry in the wrong stratum", Hc(First(shape: "kuka"), Second(shape: "moki")), "stratum 1", "lexical entry shapes");
			Mismatch("a rule in the wrong stratum", Hc(First(gloss: "MRD"), Second(gloss: "MRPLU")), "stratum 1", "morphological rule Gloss");
			Mismatch("a template in the wrong stratum", Hc(First(template: "other"), Second()), "stratum 1", "affix template name");
			Mismatch("a stratum not unordered", Hc(First(order: null), Second()), "morphologicalRuleOrder");
			Mismatch("a second table", Hc(First(table: "tbl2"), Second()), "more than one character definition table");
		}
	}
}
