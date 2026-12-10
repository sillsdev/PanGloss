using System;
using System.Collections.Generic;
using System.Linq;
using System.Text.RegularExpressions;
using System.Xml.Linq;

namespace XampleProjector
{
	/// <summary>Tests for #1096: verify-parity over several templates and strata, and author's derived --enclitic-of pairs. Forms are invented.</summary>
	internal static class VerifyParityAndEncliticTests
	{
		internal static void Run()
		{
			ParityReadsEveryTemplate();
			ParityMixedTemplateOrder();
			ParityRequiredSlot();
			EnvironmentClassAbbreviations();
			ParityEntryWithTwoAllomorphs();
			ParityReadsEveryStratum();
			ParityComparesShapesNormalized();
			EmptyHeadFeaturesAccepted();
			WordBudgetFailsLoudly();
			EngineWordCheckWiring();
			EncliticPairsAreDerived();
			XampleCountFollowsTheLexiconExport();
		}

		// ---- verify-parity: two templates, one rule in the Clitics stratum ----

		private static string TwoTemplateGrammar()
		{
			var rules = ParserShapeTests.SlotRule("mrPre", "posN", "", "mo", ParserShapeTests.AnyStem("sA"), prefix: true)
				+ ParserShapeTests.SlotRule("mrSuf", "posV", "", "ki", ParserShapeTests.AnyStem("sB"));
			var xml = ParserShapeTests.Grammar(rules, clitics: Clitics(new[] { ("mrEn", "ku") }, new[] { ("eKu", "ku") }));
			return Regex.Replace(xml, "<AffixTemplates>.*?</AffixTemplates>",
				"<AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"posN\"><Name>tN</Name><Slot optional=\"true\" morphologicalRules=\"mrPre\"><Name>slotN</Name></Slot></AffixTemplate>"
				+ "<AffixTemplate requiredPartsOfSpeech=\"posV\"><Name>tV</Name><Slot optional=\"true\" morphologicalRules=\"mrSuf\"><Name>slotV</Name></Slot></AffixTemplate></AffixTemplates>");
		}

		private static XElement HcRule(string id, string gloss, string insert) =>
			new XElement("MorphologicalRule", new XAttribute("id", id), new XElement("Gloss", gloss),
				new XElement("MorphologicalSubrules", new XElement("MorphologicalSubrule",
					new XElement("MorphologicalOutput", new XElement("InsertSegments", new XElement("PhoneticShape", insert))))));

		private static XElement HcTemplate(string slotRuleId) =>
			new XElement("AffixTemplate", new XElement("Slot", new XAttribute("optional", "true"), new XAttribute("morphologicalRules", slotRuleId), new XElement("Name", "s")));

		private static XElement HcEntry(string shape) =>
			new XElement("LexicalEntry", new XElement("Allomorphs", new XElement("Allomorph", new XElement("PhoneticShape", shape))));

		/// <summary>Morphology holds the two affix rules and both templates (swapped order), Clitics the clitic rule and its stem copy.</summary>
		private static XDocument Hc(string tNRuleId = "r1", string tVRuleId = "r2", bool withClitics = true)
		{
			var strata = new XElement("Strata",
				new XElement("Stratum",
					new XElement("MorphologicalRuleDefinitions", HcRule("r1", "MRPRE", "mo+"), HcRule("r2", "MRSUF", "+ki")),
					new XElement("AffixTemplates", HcTemplate(tVRuleId), HcTemplate(tNRuleId)),
					new XElement("LexicalEntries", HcEntry("moki"))));
			if (withClitics)
			{
				strata.Add(new XElement("Stratum",
					new XElement("MorphologicalRuleDefinitions", HcRule("r3", "MREN", "+ku")),
					new XElement("LexicalEntries", HcEntry("ku"))));
			}
			return new XDocument(new XElement("HermitCrabInput", new XElement("Language", strata)));
		}

		private static string Mismatch(Action<XDocument, GrammarModel, IDictionary<string, object>> check, XDocument hc, GrammarModel grammar)
		{
			try
			{
				check(hc, grammar, new Dictionary<string, object>());
			}
			catch (ParityMismatchException ex)
			{
				return ex.Message;
			}
			return null;
		}

		private static void ParityReadsEveryTemplate()
		{
			var grammar = ParserShapeTests.Accept("parity two-template grammar parses", TwoTemplateGrammar());
			var report = new Dictionary<string, object>();
			ParityStructure.CheckSlotOrder(Hc(), grammar, report);
			ParserShapeTests.Check("parity two templates: both orders reported", ((List<Dictionary<string, object>>)report["templateOrders"]).Count == 2 && (int)report["slotCount"] == 2);
			ParserShapeTests.Check("parity two templates: matched by rules, not position",
				(string)((List<Dictionary<string, object>>)report["templateOrders"])[0]["template"] == "tN" && ((List<string>)((List<Dictionary<string, object>>)report["templateOrders"])[0]["slotOrder"])[0] == "MRPRE");
			var message = Mismatch(ParityStructure.CheckSlotOrder, Hc(tNRuleId: "r2", tVRuleId: "r2"), grammar);
			ParserShapeTests.Check("parity templates with the wrong rules are refused naming the template", message != null && message.Contains("\"tN\""));
		}

		/// <summary>
		/// A template with two prefix slots and one suffix slot, declared prefix-1, suffix, prefix-2 (innermost first per direction).
		/// HCLoader lists suffix slots, then the prefix slots in declaration order once PrefixSlotsRS is authored reversed (HCLoader.cs:298);
		/// the old expectation (declaration order or its exact reverse) matched neither.
		/// </summary>
		private static void ParityMixedTemplateOrder()
		{
			var rules = ParserShapeTests.SlotRule("mrP1", "posN", "", "mo", ParserShapeTests.AnyStem("sA"), prefix: true)
				+ ParserShapeTests.SlotRule("mrS1", "posN", "", "ki", ParserShapeTests.AnyStem("sB"))
				+ ParserShapeTests.SlotRule("mrP2", "posN", "", "ba", ParserShapeTests.AnyStem("sC"), prefix: true);
			var xml = Regex.Replace(ParserShapeTests.Grammar(rules), "<AffixTemplates>.*?</AffixTemplates>",
				"<AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"posN\"><Name>tMix</Name>"
				+ "<Slot optional=\"true\" morphologicalRules=\"mrP1\"><Name>slotP1</Name></Slot>"
				+ "<Slot optional=\"true\" morphologicalRules=\"mrS1\"><Name>slotS1</Name></Slot>"
				+ "<Slot optional=\"true\" morphologicalRules=\"mrP2\"><Name>slotP2</Name></Slot></AffixTemplate></AffixTemplates>");
			var grammar = ParserShapeTests.Accept("parity mixed template grammar parses", xml);
			XDocument Produced(params string[] ruleIds)
			{
				var template = new XElement("AffixTemplate", ruleIds.Select(id => new XElement("Slot", new XAttribute("optional", "true"), new XAttribute("morphologicalRules", id), new XElement("Name", "s"))));
				return new XDocument(new XElement("HermitCrabInput", new XElement("Language", new XElement("Strata", new XElement("Stratum",
					new XElement("MorphologicalRuleDefinitions", HcRule("r1", "MRP1", "mo+"), HcRule("r2", "MRS1", "+ki"), HcRule("r3", "MRP2", "ba+")),
					new XElement("AffixTemplates", template))))));
			}
			var report = new Dictionary<string, object>();
			ParityStructure.CheckSlotOrder(Produced("r2", "r1", "r3"), grammar, report);
			ParserShapeTests.Check("parity mixed template: suffix slots, then prefix slots in declaration order", report.ContainsKey("templateOrders"));
			ParserShapeTests.Check("parity mixed template: prefix slots in reverse order are refused",
				Mismatch(ParityStructure.CheckSlotOrder, Produced("r2", "r3", "r1"), grammar) != null);
			ParserShapeTests.Check("parity mixed template: declaration order with prefixes first is refused",
				Mismatch(ParityStructure.CheckSlotOrder, Produced("r1", "r2", "r3"), grammar) != null);
		}

		/// <summary>
		/// A required slot (optional="false") is a legitimate authored slot: HCLoader copies IMoInflAffixSlot.Optional onto the HC slot
		/// (HCLoader.cs:1773), so verify compares optionality with the fixture's instead of demanding optional="true".
		/// </summary>
		private static void ParityRequiredSlot()
		{
			var rules = ParserShapeTests.SlotRule("mrNum", "posN", "", "wa", ParserShapeTests.AnyStem("sA"));
			var xml = Regex.Replace(ParserShapeTests.Grammar(rules), "<Slot optional=\"true\"", "<Slot optional=\"false\"");
			var grammar = ParserShapeTests.Accept("parity required slot grammar parses", xml);
			XDocument Produced(string optional) =>
				new XDocument(new XElement("HermitCrabInput", new XElement("Language", new XElement("Strata", new XElement("Stratum",
					new XElement("MorphologicalRuleDefinitions", HcRule("r1", "MRNUM", "+wa")),
					new XElement("AffixTemplates", new XElement("AffixTemplate", new XElement("Slot", new XAttribute("optional", optional), new XAttribute("morphologicalRules", "r1"), new XElement("Name", "slotNum")))))))));
			ParserShapeTests.Check("parity required slot: produced required slot accepted", Mismatch(ParityStructure.CheckSlotOrder, Produced("false"), grammar) == null);
			ParserShapeTests.Check("parity required slot: produced optional slot refused", Mismatch(ParityStructure.CheckSlotOrder, Produced("true"), grammar) != null);
		}

		/// <summary>
		/// HCLoader splits an environment on '_' and ends tokens at '#', '[', '(' (HCLoader.cs:2309-2315, 2469-2510), so a class named
		/// "nc_ei" is authored with Abbreviation "nc-ei"; two classes that collide after that, or a literal segment the string cannot hold,
		/// are refused rather than authored wrongly.
		/// </summary>
		private static void EnvironmentClassAbbreviations()
		{
			ParserShapeTests.Check("env abbreviation: '_' and brackets replaced", FieldWorksEnvironmentSyntax.Abbreviation("nc_e[i]#(x)") == "nc-e-i---x-");
			ParserShapeTests.Check("env abbreviation: plain name unchanged", FieldWorksEnvironmentSyntax.Abbreviation("Vowel 2") == "Vowel 2");
			var rule = ParserShapeTests.SlotRule("mrPre", "posN", "", "mo", ParserShapeTests.AnyStem("sA"), prefix: true);
			var twoClasses = "<SegmentNaturalClass id=\"ncC\"><Name>C</Name><Segment segment=\"cK\"/><Segment segment=\"cT\"/></SegmentNaturalClass>";
			var xml = ParserShapeTests.Grammar(rule);
			ParserShapeTests.RefuseNaming("env abbreviation: colliding classes refused",
				xml.Replace(twoClasses, twoClasses + "<SegmentNaturalClass id=\"ncV1\"><Name>v_x</Name><Segment segment=\"cA\"/></SegmentNaturalClass><SegmentNaturalClass id=\"ncV2\"><Name>v-x</Name><Segment segment=\"cO\"/></SegmentNaturalClass>"),
				"\"ncV1\"", "\"ncV2\"", "v-x");
			ParserShapeTests.Accept("env abbreviation: an underscore class name is accepted",
				xml.Replace(twoClasses, twoClasses.Replace("<Name>C</Name>", "<Name>nc_kt</Name>")));
			var withEnv = ParserShapeTests.SlotRule("mrPre", "posN", "", "mo", ParserShapeTests.AnyStem("sA"), prefix: true,
				requiredEnvironments: "<RequiredEnvironments><Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment=\"cA\"/></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment></RequiredEnvironments>");
			ParserShapeTests.RefuseNaming("env abbreviation: literal segment holding '_' refused",
				ParserShapeTests.Grammar(withEnv).Replace("<Representation>a</Representation>", "<Representation>a_a</Representation>"), "\"cA\"", "environment string");
		}

		/// <summary>An entry with two allomorphs: the produced entry lists them in the fixture's order (alternate forms, then the lexeme form).</summary>
		private static void ParityEntryWithTwoAllomorphs()
		{
			var xml = ParserShapeTests.Grammar(ParserShapeTests.SlotRule("mrPlu", "posN", "", "plu", ParserShapeTests.AnyStem("s1")))
				.Replace("<Allomorph id=\"aMoki\"><PhoneticShape>moki</PhoneticShape></Allomorph>",
					"<Allomorph id=\"aMoki\"><PhoneticShape>moki</PhoneticShape></Allomorph><Allomorph id=\"aKuta\"><PhoneticShape>kuta</PhoneticShape></Allomorph>");
			var grammar = ParserShapeTests.Accept("parity two-allomorph entry grammar parses", xml);
			XDocument Produced(params string[] shapes) =>
				new XDocument(new XElement("HermitCrabInput", new XElement("Language", new XElement("Strata", new XElement("Stratum",
					new XElement("LexicalEntries", new XElement("LexicalEntry", new XElement("Allomorphs",
						shapes.Select(sh => new XElement("Allomorph", new XElement("PhoneticShape", sh)))))))))));
			ParserShapeTests.Check("parity two allomorphs: fixture order accepted",
				Mismatch(ParityStructure.CheckLexicalEntries, Produced("moki", "kuta"), grammar) == null);
			ParserShapeTests.Check("parity two allomorphs: swapped order refused",
				Mismatch(ParityStructure.CheckLexicalEntries, Produced("kuta", "moki"), grammar) != null);
		}

		/// <summary>LCM decomposes text when it reads a project and composes it when it writes one, so a reopened project's shape can differ from the fixture's in form alone.</summary>
		private static void ParityComparesShapesNormalized()
		{
			var xml = ParserShapeTests.Grammar(ParserShapeTests.SlotRule("mrPlu", "posN", "", "plu", ParserShapeTests.AnyStem("s1")))
				.Replace("<PhoneticShape>moki</PhoneticShape>", "<PhoneticShape>m\u00f3ki</PhoneticShape>")
				.Replace("</SegmentDefinitions>", "<SegmentDefinition id=\"cOAcute\"><Representations><Representation>\u00f3</Representation></Representations></SegmentDefinition></SegmentDefinitions>");
			var grammar = ParserShapeTests.Accept("parity composed-shape grammar parses", xml);
			XDocument Produced(string shape) =>
				new XDocument(new XElement("HermitCrabInput", new XElement("Language", new XElement("Strata", new XElement("Stratum",
					new XElement("LexicalEntries", HcEntry(shape)))))));
			ParserShapeTests.Check("parity shape: decomposed spelling of a composed fixture shape accepted",
				Mismatch(ParityStructure.CheckLexicalEntries, Produced("mo\u0301ki"), grammar) == null);
			ParserShapeTests.Check("parity shape: a different letter is still refused",
				Mismatch(ParityStructure.CheckLexicalEntries, Produced("moku"), grammar) != null);
		}

		private static void EmptyHeadFeaturesAccepted()
		{
			var xml = ParserShapeTests.Grammar(ParserShapeTests.SlotRule("mrPlu", "posN", "", "plu", ParserShapeTests.AnyStem("s1")));
			ParserShapeTests.Accept("empty <HeadFeatures /> is accepted", xml.Replace("<Strata>", "<HeadFeatures /><Strata>"));
			ParserShapeTests.RefuseNaming("a real head feature system is still refused",
				xml.Replace("<Strata>", "<HeadFeatures><SymbolicFeature id=\"hf\"><Name>agr</Name><Symbols><Symbol id=\"hs\">sg</Symbol></Symbols></SymbolicFeature></HeadFeatures><Strata>"),
				"HeadFeatures");
		}

		/// <summary>The budget a word may spend before verify-parity reports it not verified (#1100); slow and heavy work is invented.</summary>
		private static void WordBudgetFailsLoudly()
		{
			var verdict = WordBudget.Run(() => 7, null, null, out var unlimited);
			ParserShapeTests.Check("budget off: runs inline and returns the result", verdict == BudgetVerdict.Done && unlimited == 7);
			verdict = WordBudget.Run(() => 8, 5, 1000, out var inBudget, () => 10);
			ParserShapeTests.Check("budget on, work within it: Done with the result", verdict == BudgetVerdict.Done && inBudget == 8);

			var release = new System.Threading.ManualResetEventSlim(false);
			verdict = WordBudget.Run(() => { release.Wait(); return 1; }, 1, null, out _, null, 20);
			ParserShapeTests.Check("budget: work still running after the time budget is TimedOut", verdict == BudgetVerdict.TimedOut);
			var growth = 0L;
			verdict = WordBudget.Run(() => { release.Wait(); return 1; }, null, 100, out _, () => growth += 101, 20);
			ParserShapeTests.Check("budget: working set over the cap is OverMemory", verdict == BudgetVerdict.OverMemory);
			release.Set();

			var threw = false;
			try
			{
				WordBudget.Run<int>(() => throw new InvalidOperationException("boom"), 5, null, out _);
			}
			catch (InvalidOperationException)
			{
				threw = true;
			}
			ParserShapeTests.Check("budget: an exception in the work is rethrown, not swallowed", threw);

			var words = new[] { "kita", "motu", "pase" };
			var message = WordBudget.NotVerifiedMessage(BudgetVerdict.TimedOut, words, 1, 30, null);
			ParserShapeTests.Check("budget message names the word and the budget", message.Contains("\"motu\" not verified") && message.Contains("exceeded 30 s"));
			var oom = WordBudget.NotVerifiedMessage(BudgetVerdict.OverMemory, words, 1, 30, null);
			ParserShapeTests.Check("out-of-memory with no cap set says so, not an empty cap", oom.Contains("ran out of memory") && !oom.Contains("exceeded  MB"));
			ParserShapeTests.Check("budget message lists the word and those after it, not those before",
				message.Contains("words not verified: motu, pase") && !message.Contains("kita"));
			ParserShapeTests.Check("limit expected and hit: no failure (its own outcome)",
				WordBudget.LimitFailure(true, BudgetVerdict.TimedOut, 0, words, 1, 30, null) == null
				&& WordBudget.LimitFailure(true, BudgetVerdict.OverMemory, 0, words, 1, null, 512) == null);
			var finished = WordBudget.LimitFailure(true, BudgetVerdict.Done, 3, words, 1, 30, null);
			ParserShapeTests.Check("limit expected but the word finished: FAIL naming the count",
				finished != null && finished.Contains("expected resource-limit for \"motu\", got 3 analyses"));
			ParserShapeTests.Check("limit not expected but hit: FAIL as not verified",
				WordBudget.LimitFailure(false, BudgetVerdict.TimedOut, 0, words, 1, 30, null).Contains("not verified"));
			ParserShapeTests.Check("no limit expected and none hit: no failure",
				WordBudget.LimitFailure(false, BudgetVerdict.Done, 2, words, 1, 30, null) == null);
			ParserShapeTests.Check("budget message for memory names the cap",
				WordBudget.NotVerifiedMessage(BudgetVerdict.OverMemory, words, 0, null, 512).Contains("exceeded 512 MB"));
		}

		/// <summary>The decisions around each word of the HC-engine check, with stand-ins for Machine; words are invented.</summary>
		private static void EngineWordCheckWiring()
		{
			var release = new System.Threading.ManualResetEventSlim(false);
			var order = new List<string>();
			int Parse(string word)
			{
				lock (order)
					order.Add(word);
				if (word == "slowa")
				{
					release.Wait();
					return 9;
				}
				return word.Length == 4 ? 1 : 0;
			}
			bool Outside(string word) => word == "xqz";
			var given = new List<(string, int)> { ("slowa", -2), ("kita", 1), ("xqz", -1), ("motu", 1), ("pasepa", 0) };
			var outcome = EngineWordCheck.Run(given, Outside, Parse, 1, null, () => 0, 20);
			release.Set();
			ParserShapeTests.Check("engine words: summary counts verified, skipped and resource-limit",
				outcome.Summary == "3 verified, 1 skipped, 1 resource-limit");
			ParserShapeTests.Check("engine words: the resource-limit word runs last",
				order.Count == 4 && order[3] == "slowa" && order.IndexOf("kita") < 3);
			ParserShapeTests.Check("engine words: each word keeps its own outcome",
				string.Join(",", outcome.Words.Select(w => w.Key + "=" + w.Value)) == "kita=1,xqz=skip,motu=1,pasepa=0,slowa=resource-limit");

			string Failure(List<(string, int)> words, Func<string, int> parse = null, int? timeout = null)
			{
				try
				{
					EngineWordCheck.Run(words, Outside, parse ?? (w => 1), timeout, null, () => 0, 20);
				}
				catch (ParityMismatchException ex)
				{
					return ex.Message;
				}
				return null;
			}
			var skippedLimit = Failure(new List<(string, int)> { ("xqz", -2) }, null, 1);
			ParserShapeTests.Check("engine words: a skipped word expected as resource-limit fails",
				skippedLimit != null && skippedLimit.Contains("expected resource-limit for \"xqz\"") && skippedLimit.Contains("skipped"));
			var finished = Failure(new List<(string, int)> { ("kita", -2) }, null, 1);
			ParserShapeTests.Check("engine words: a word expected as resource-limit that finishes fails",
				finished != null && finished.Contains("got 1 analyses"));
			var wrongSkip = Failure(new List<(string, int)> { ("kita", -1) });
			ParserShapeTests.Check("engine words: a word that parses but was expected skipped fails", wrongSkip != null && wrongSkip.Contains("to be skipped"));

			var slow = new System.Threading.ManualResetEventSlim(false);
			var notVerified = Failure(new List<(string, int)> { ("kita", 1), ("motu", 1) }, w => { if (w == "motu") slow.Wait(); return 1; }, 1);
			slow.Set();
			ParserShapeTests.Check("engine words: an unexpected limit hit fails naming the word and those after it",
				notVerified != null && notVerified.Contains("\"motu\" not verified") && !notVerified.Contains("kita"));

			var heap = 0L;
			var growing = new System.Threading.ManualResetEventSlim(false);
			var overMemory = WordBudget.Run(() => { growing.Wait(); return 1; }, null, 100, out _, () => heap += 60, 20);
			growing.Set();
			ParserShapeTests.Check("budget: memory is growth over the word's own baseline, not the absolute level",
				overMemory == BudgetVerdict.OverMemory);
			var steady = WordBudget.Run(() => 5, null, 100, out var five, () => 5000, 20);
			ParserShapeTests.Check("budget: a high absolute heap with no growth is not over memory", steady == BudgetVerdict.Done && five == 5);
			var oom = WordBudget.Run<int>(() => throw new OutOfMemoryException(), 5, null, out _);
			ParserShapeTests.Check("budget: OutOfMemoryException in the work is the over-memory verdict", oom == BudgetVerdict.OverMemory);
			var stuck = WordBudget.NotVerifiedMessage(BudgetVerdict.WorkerStuck, new[] { "kita", "motu" }, 1, 30, null);
			ParserShapeTests.Check("budget: a worker that will not stop is reported, and always fails",
				stuck.Contains("did not stop") && WordBudget.LimitFailure(true, BudgetVerdict.WorkerStuck, 0, new[] { "kita", "motu" }, 1, 30, null) != null);
		}

		private static void ParityReadsEveryStratum()
		{
			var grammar = ParserShapeTests.Accept("parity grammar with a Clitics rule parses", TwoTemplateGrammar());
			var report = new Dictionary<string, object>();
			ParityStructure.CheckMorphologicalRules(Hc(), grammar, report);
			ParserShapeTests.Check("parity counts the rule in the Clitics stratum", (int)report["morphologicalRuleCount"] == 3);
			ParityStructure.CheckLexicalEntries(Hc(), grammar, report);
			ParserShapeTests.Check("parity counts the stem copy in the Clitics stratum", (int)report["lexicalEntryCount"] == 2);
			var message = Mismatch(ParityStructure.CheckMorphologicalRules, Hc(withClitics: false), grammar);
			ParserShapeTests.Check("parity without the Clitics stratum reports 2 of 3 rules", message != null && message.Contains("expected 3") && message.Contains("found 2"));
		}

		// ---- author: --enclitic-of derived from the grammar ----

		private static string Clitics((string Rule, string Shape)[] rules, (string Entry, string Shape)[] entries)
		{
			var ruleXml = string.Concat(rules.Select(r =>
				$"<MorphologicalRule id=\"{r.Rule}\"><Name>{r.Rule}</Name><MorphologicalSubrules><MorphologicalSubrule id=\"sub{r.Rule}\"><MorphologicalInput>{ParserShapeTests.AnyStem("c" + r.Rule)}</MorphologicalInput>"
				+ $"<MorphologicalOutput><CopyFromInput index=\"c{r.Rule}\"/><InsertSegments><PhoneticShape>{r.Shape}</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>{r.Rule.ToUpperInvariant()}</MorphemeId></MorphologicalRule>"));
			var entryXml = string.Concat(entries.Select(e =>
				$"<LexicalEntry id=\"{e.Entry}\" partOfSpeech=\"posN\"><Allomorphs><Allomorph id=\"a{e.Entry}\"><PhoneticShape>{e.Shape}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>{e.Entry.ToUpperInvariant()}</MorphemeId></LexicalEntry>"));
			return $"<Stratum characterDefinitionTable=\"t1\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"{string.Join(" ", rules.Select(r => r.Rule))}\"><Name>Clitics</Name>"
				+ $"<MorphologicalRuleDefinitions>{ruleXml}</MorphologicalRuleDefinitions><LexicalEntries>{entryXml}</LexicalEntries></Stratum>";
		}

		private static GrammarModel WithClitics((string, string)[] rules, (string, string)[] entries) =>
			ParserShapeTests.Accept("enclitic grammar parses", ParserShapeTests.Grammar(ParserShapeTests.SlotRule("mrPlu", "posN", "", "plu", ParserShapeTests.AnyStem("s1")), clitics: Clitics(rules, entries)));

		private static void EncliticPairsAreDerived()
		{
			var none = new Dictionary<string, string>();
			var grammar = WithClitics(new[] { ("mrKu", "ku"), ("mrTa", "ta") }, new[] { ("eTa", "ta"), ("eKu", "ku") });
			var pairs = EncliticPairing.DeriveEncliticPairs(grammar, none);
			ParserShapeTests.Check("enclitic pairs derived by shape regardless of order", pairs.Count == 2 && pairs["eKu"] == "mrKu" && pairs["eTa"] == "mrTa");

			grammar = WithClitics(new[] { ("mrKu", "ku"), ("mrTa", "ku") }, new[] { ("eKu", "ku"), ("eTa", "ku") });
			var message = Throws(() => EncliticPairing.DeriveEncliticPairs(grammar, none));
			ParserShapeTests.Check("enclitic ambiguous shape is refused naming the rule", message != null && message.Contains("\"mrKu\"") && message.Contains("--enclitic-of"));
			pairs = EncliticPairing.DeriveEncliticPairs(grammar, new Dictionary<string, string> { ["eTa"] = "mrKu", ["eKu"] = "mrTa" });
			ParserShapeTests.Check("enclitic explicit pairs override and are kept", pairs["eTa"] == "mrKu" && pairs["eKu"] == "mrTa");

			grammar = WithClitics(new[] { ("mrKu", "ku") }, new[] { ("eTa", "ta") });
			message = Throws(() => EncliticPairing.DeriveEncliticPairs(grammar, none));
			ParserShapeTests.Check("enclitic rule with no stem copy is refused naming the rule", message != null && message.Contains("\"mrKu\"") && message.Contains("no stem entry copy"));
		}

		// ---- XAMPLE \lx count, per FxtM3ParserToXAmpleLex.xsl ----

		private static void XampleCountFollowsTheLexiconExport()
		{
			ParityStructure.LexEntryShape Entry(int msas = 1, Action<ParityStructure.LexEntryShape> more = null)
			{
				var e = new ParityStructure.LexEntryShape { MsaCount = msas };
				more?.Invoke(e);
				return e;
			}
			int Count(params ParityStructure.LexEntryShape[] entries) => ParityStructure.ExpectedXampleLexRecords(entries);

			ParserShapeTests.Check("xample count: one record per (entry, MSA); an entry's env-copy allomorphs add none", Count(Entry(), Entry(), Entry(2)) == 4);
			ParserShapeTests.Check("xample count: an enclitic entry writes 2 records (affix and root)", Count(Entry(more: e => e.IsEnclitic = true)) == 2);
			ParserShapeTests.Check("xample count: a circumfix entry writes 2 records (suffix half)", Count(Entry(more: e => { e.IsCircumfix = true; e.HasPrefixForm = true; e.HasSuffixForm = true; })) == 2);
			ParserShapeTests.Check("xample count: a circumfix with an infix half after a prefix half writes 3", Count(Entry(more: e => { e.IsCircumfix = true; e.HasPrefixForm = true; e.HasInfixForm = true; e.HasSuffixForm = true; })) == 3);
			ParserShapeTests.Check("xample count: a circumfix form on a non-circumfix entry adds nothing", Count(Entry(more: e => e.HasSuffixForm = true)) == 1);
			ParserShapeTests.Check("xample count: a typed variant writes one record per component MSA", Count(Entry(0, e => e.TypedReferenceComponentMsaCounts = new[] { 2 }), Entry(2)) == 4);
			ParserShapeTests.Check("xample count: an untyped variant reference writes none", Count(Entry(0), Entry()) == 1);
			// The affix-environment-copies witness: 5 rule entries + 9 stem entries + 1 circumfix suffix half = 15.
			var witness = Enumerable.Range(0, 4).Select(_ => Entry()).Concat(new[] { Entry(more: e => { e.IsCircumfix = true; e.HasPrefixForm = true; e.HasSuffixForm = true; }) }).Concat(Enumerable.Range(0, 9).Select(_ => Entry())).ToArray();
			ParserShapeTests.Check("xample count: the affix-environment-copies witness shape is 15", Count(witness) == 15);
		}

		private static string Throws(Action action)
		{
			try
			{
				action();
			}
			catch (GrammarAuthorException ex)
			{
				return ex.Message;
			}
			return null;
		}
	}
}
