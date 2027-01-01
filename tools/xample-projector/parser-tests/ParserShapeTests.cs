using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.RegularExpressions;
using System.Xml.Linq;

namespace XampleProjector
{
	/// <summary>
	/// GrammarParser shape tests for issue #1091: the three shapes the conformance witnesses use that `author`
	/// must accept (an empty slot outputPartOfSpeech, a stem pattern carrying folded environment context, a
	/// second stratum named Clitics_&lt;suffix&gt;) and the nearby shapes it must keep refusing. Forms are invented.
	/// </summary>
	internal static class ParserShapeTests
	{
		private static int _failures;

		private static int Main()
		{
			Shape1EmptyOutputPartOfSpeech();
			Shape2FoldedStemSideContext();
			Shape3SecondStratumNamedCliticsSuffix();
			VerifyParityAndEncliticTests.Run();
			CopyFlagGuardTests.Run();
			EngineOnlyVerifyTests.Run();
			WordCpuBudgetTests.Run();
			PhonologicalFeatureTests.Run();
			PhonologicalRuleTests.Run();
			MprGroupAndLoopTests.Run();
			StrataTests.Run();
			StrataLayoutTests.Run();
			RepeatLimitAndGuesserTests.Run();
			DerivationalRuleTests.Run();
			AffixBoundaryTests.Run();
			PhonologicalRuleBodyTests.Run();
			PinSetTests.Run();
			CheckedInCaptureTests.Run();
			if (_failures > 0)
			{
				Console.Error.WriteLine($"{_failures} check(s) FAILED");
				return 1;
			}
			Console.WriteLine("all parser shape checks passed");
			return 0;
		}

		// ---- shape 1: slot rule, required POS set, outputPartOfSpeech empty or absent = no POS change ----

		private static void Shape1EmptyOutputPartOfSpeech()
		{
			foreach (var outputAttribute in new[] { " outputPartOfSpeech=\"\"", "" })
			{
				var g = Accept($"shape1 output{(outputAttribute == "" ? " absent" : " empty")}", Grammar(rules: SlotRule("mrPlu", "posN", outputAttribute, "plu", AnyStem("s1"))));
				Check("shape1 output POS is null (no change)", g.MorphologicalRules["mrPlu"].OutputPartOfSpeechId == null);
				Check("shape1 required POS kept", g.MorphologicalRules["mrPlu"].RequiredPartOfSpeechId == "posN");
			}
			Accept("shape1 output equals required", Grammar(rules: SlotRule("mrPlu", "posN", " outputPartOfSpeech=\"posN\"", "plu", AnyStem("s1"))));
			var message = Refuse("shape1 output differs from required", Grammar(rules: SlotRule("mrPlu", "posN", " outputPartOfSpeech=\"posV\"", "plu", AnyStem("s1"))));
			Check("shape1 refusal names the rule and both parts of speech", message.Contains("mrPlu") && message.Contains("posN") && message.Contains("posV"));
		}

		// ---- shape 2: stem-side context folded into the input pattern, as HCLoader writes it ----

		private static void Shape2FoldedStemSideContext()
		{
			// Prefix: right context [C] then the any-star (HCLoader.cs:1632-1650): an environment "/ _ [C]".
			var prefix = SlotRule("mrPre", "posN", "", "mo", Pattern("s2", Ctx("ncC") + AnyStar()), prefix: true);
			var env = OnlyEnvironment(Accept("shape2 prefix right context + any-star", Grammar(rules: prefix)), "submrPre");
			Check("shape2 prefix: one right term, left empty, not anchored", env.RightTerms.Count == 1 && env.RightTerms[0].NaturalClassId == "ncC" && env.LeftTerms.Count == 0 && !env.RightAnchoredAtWordEnd);

			// Prefix without the any-star: the context ends in "#", so it is anchored at the word end.
			prefix = SlotRule("mrPre", "posN", "", "mo", Pattern("s2", Ctx("ncC")), prefix: true);
			env = OnlyEnvironment(Accept("shape2 prefix anchored", Grammar(rules: prefix)), "submrPre");
			Check("shape2 prefix without any-star is anchored at word end", env.RightAnchoredAtWordEnd && env.RightTerms.Count == 1);

			// Prefix, literal segment and an optional term, in document order.
			prefix = SlotRule("mrPre", "posN", "", "mo", Pattern("s2", Seg("cA") + Opt01(Ctx("ncC")) + AnyStar()), prefix: true);
			env = OnlyEnvironment(Accept("shape2 prefix literal + optional", Grammar(rules: prefix)), "submrPre");
			Check("shape2 prefix terms in order", env.RightTerms.Count == 2 && env.RightTerms[0].LiteralSegmentId == "cA" && !env.RightTerms[0].Optional && env.RightTerms[1].NaturalClassId == "ncC" && env.RightTerms[1].Optional);

			// Suffix: the any-star then left context (HCLoader.cs:1600-1630): an environment "/ [C] _".
			var suffix = SlotRule("mrSuf", "posN", "", "ki", Pattern("s2", AnyStar() + Ctx("ncC")), prefix: false);
			env = OnlyEnvironment(Accept("shape2 suffix any-star + left context", Grammar(rules: suffix)), "submrSuf");
			Check("shape2 suffix: one left term, right empty, not anchored", env.LeftTerms.Count == 1 && env.RightTerms.Count == 0 && !env.LeftAnchoredAtWordStart);

			suffix = SlotRule("mrSuf", "posN", "", "ki", Pattern("s2", Ctx("ncC")), prefix: false);
			env = OnlyEnvironment(Accept("shape2 suffix anchored", Grammar(rules: suffix)), "submrSuf");
			Check("shape2 suffix without any-star is anchored at word start", env.LeftAnchoredAtWordStart && env.LeftTerms.Count == 1);

			// A prefix subrule that also has its left context as a RequiredEnvironment: one environment, both sides.
			prefix = SlotRule("mrPre", "posN", "", "mo", Pattern("s2", Ctx("ncC") + AnyStar()), prefix: true,
				requiredEnvironments: "<RequiredEnvironments><Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment=\"cA\"/></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment></RequiredEnvironments>");
			var g = Accept("shape2 prefix folded right + left environment", Grammar(rules: prefix));
			var subrule = g.MorphologicalRules["mrPre"].Subrules[0];
			Check("shape2 merged into one environment with both sides", subrule.RequiredEnvironments.Count == 1 && subrule.RequiredEnvironments[0].LeftTerms.Count == 1 && subrule.RequiredEnvironments[0].RightTerms.Count == 1);

			// The any-stem pattern still yields no environment.
			g = Accept("shape2 any-stem unchanged", Grammar(rules: SlotRule("mrPre", "posN", "", "mo", AnyStem("s2"), prefix: true)));
			Check("shape2 any-stem has no environment", g.MorphologicalRules["mrPre"].Subrules[0].RequiredEnvironments.Count == 0);

			// Refusals: shapes HCLoader never writes, each named.
			RefuseNaming("shape2 featureless class as context", Grammar(rules: SlotRule("mrPre", "posN", "", "mo", Pattern("s2", Ctx("ncAny") + AnyStar()), prefix: true)), "mrPre", "natural class");
			RefuseNaming("shape2 context only the any-star", Grammar(rules: SlotRule("mrPre", "posN", "", "mo", Pattern("s2", AnyStar()), prefix: true)), "mrPre", "stem pattern");
			RefuseNaming("shape2 optional term with bound 0..-1", Grammar(rules: SlotRule("mrPre", "posN", "", "mo", Pattern("s2", "<OptionalSegmentSequence min=\"0\" max=\"-1\">" + Ctx("ncC") + "</OptionalSegmentSequence>" + AnyStar()), prefix: true)), "mrPre", "min=\"0\" max=\"1\"");
			RefuseNaming("shape2 any-star on the wrong side for a prefix", Grammar(rules: SlotRule("mrPre", "posN", "", "mo", Pattern("s2", AnyStar() + Ctx("ncC")), prefix: true)), "mrPre", "stem-pattern optional term");
			RefuseNaming("shape2 right environment and folded right context", Grammar(rules: SlotRule("mrPre", "posN", "", "mo", Pattern("s2", Ctx("ncC") + AnyStar()), prefix: true,
				requiredEnvironments: "<RequiredEnvironments><Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment=\"cA\"/></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment></RequiredEnvironments>")), "mrPre", "writes each side once");
			RefuseNaming("shape2 two environments and folded context", Grammar(rules: SlotRule("mrPre", "posN", "", "mo", Pattern("s2", Ctx("ncC") + AnyStar()), prefix: true,
				requiredEnvironments: "<RequiredEnvironments><Environment/><Environment/></RequiredEnvironments>")), "mrPre", "more than one RequiredEnvironment");
		}

		// ---- shape 3: a second stratum named Clitics_<suffix> (the suite's merged-cell naming) ----

		private static void Shape3SecondStratumNamedCliticsSuffix()
		{
			foreach (var name in new[] { "Clitics", "Clitics_zz" })
			{
				var g = Accept($"shape3 second stratum {name}", Grammar(rules: SlotRule("mrPlu", "posN", "", "plu", AnyStem("s3")), clitics: CliticStratum(name)));
				Check($"shape3 {name}: clitic rule recognised", g.MorphologicalRules["mrEn"].IsClitic);
			}

			var other = Accept("shape3 second stratum not Clitics is a custom stratum", Grammar(rules: SlotRule("mrPlu", "posN", "", "plu", AnyStem("s3")), clitics: CliticStratum("Phonology")));
			Check("shape3 the second stratum is read as a stratum of its own, not as Clitics", other != null && other.Strata.Count == 2 && !other.MorphologicalRules["mrEn"].IsClitic);
			Refuse("shape3 both strata named Clitics", Grammar(mainName: "Clitics_aa", rules: SlotRule("mrPlu", "posN", "", "plu", AnyStem("s3")), clitics: CliticStratum("Clitics_bb")));
			Refuse("shape3 Clitics stratum first", Grammar(mainName: "Clitics", rules: SlotRule("mrPlu", "posN", "", "plu", AnyStem("s3")), clitics: CliticStratum("Main2")));
		}

		// ---- invented grammar builders ----

		internal static string AnyStem(string id) => Pattern(id, "<OptionalSegmentSequence min=\"1\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\"/></OptionalSegmentSequence>");
		private static string AnyStar() => "<OptionalSegmentSequence min=\"0\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\"/></OptionalSegmentSequence>";
		private static string Ctx(string naturalClass) => $"<SimpleContext naturalClass=\"{naturalClass}\"/>";
		private static string Seg(string segment) => $"<Segment segment=\"{segment}\"/>";
		private static string Opt01(string inner) => $"<OptionalSegmentSequence min=\"0\" max=\"1\">{inner}</OptionalSegmentSequence>";
		private static string Pattern(string id, string children) => $"<PhoneticSequence id=\"{id}\">{children}</PhoneticSequence>";

		internal static string SlotRule(string id, string requiredPos, string outputAttribute, string shape, string stemSequence, bool prefix = false, string requiredEnvironments = "")
		{
			var stemId = Regex.Match(stemSequence, "id=\"([^\"]+)\"").Groups[1].Value;
			var output = prefix
				? $"<InsertSegments><PhoneticShape>{shape}</PhoneticShape></InsertSegments><CopyFromInput index=\"{stemId}\"/>"
				: $"<CopyFromInput index=\"{stemId}\"/><InsertSegments><PhoneticShape>{shape}</PhoneticShape></InsertSegments>";
			return $"<MorphologicalRule id=\"{id}\" requiredPartsOfSpeech=\"{requiredPos}\"{outputAttribute}><Name>{id}</Name><MorphologicalSubrules>"
				+ $"<MorphologicalSubrule id=\"sub{id}\"><MorphologicalInput>{stemSequence}</MorphologicalInput><MorphologicalOutput>{output}</MorphologicalOutput>{requiredEnvironments}</MorphologicalSubrule>"
				+ $"</MorphologicalSubrules><MorphemeId>{id.ToUpperInvariant()}</MorphemeId></MorphologicalRule>";
		}

		private static string CliticStratum(string name) =>
			$"<Stratum characterDefinitionTable=\"t1\" morphologicalRuleOrder=\"unordered\" morphologicalRules=\"mrEn\"><Name>{name}</Name><MorphologicalRuleDefinitions>"
			+ "<MorphologicalRule id=\"mrEn\"><Name>mrEn</Name><MorphologicalSubrules><MorphologicalSubrule id=\"subEn\"><MorphologicalInput>" + AnyStem("sEn") + "</MorphologicalInput>"
			+ "<MorphologicalOutput><CopyFromInput index=\"sEn\"/><InsertSegments><PhoneticShape>ku</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>EN</MorphemeId></MorphologicalRule>"
			+ "</MorphologicalRuleDefinitions><LexicalEntries><LexicalEntry id=\"eKu\" partOfSpeech=\"posN\"><Allomorphs><Allomorph id=\"aKu\"><PhoneticShape>ku</PhoneticShape></Allomorph></Allomorphs><MorphemeId>KU</MorphemeId></LexicalEntry></LexicalEntries></Stratum>";

		/// <summary>One stratum with one stem, the rule's slot, and optionally a second stratum.</summary>
		internal static string Grammar(string rules, string clitics = "", string mainName = "Main", string phonologicalRules = "", string phonologicalRuleIds = null)
		{
			var slotRules = Regex.Matches(rules, "<MorphologicalRule id=\"([^\"]+)\"").Cast<Match>().Select(m => m.Groups[1].Value).ToList();
			return "<?xml version=\"1.0\" encoding=\"utf-8\"?><HermitCrabInput><Language><Name>ShapeProbe</Name>"
				+ "<PartsOfSpeech><PartOfSpeech id=\"posN\"><Name>n</Name></PartOfSpeech><PartOfSpeech id=\"posV\"><Name>v</Name></PartOfSpeech></PartsOfSpeech>"
				+ "<CharacterDefinitionTable id=\"t1\"><Name>Main</Name><SegmentDefinitions>"
				+ string.Concat(new[] { "cA:a", "cK:k", "cT:t", "cM:m", "cO:o", "cI:i", "cU:u" }.Select(x => $"<SegmentDefinition id=\"{x.Split(':')[0]}\"><Representations><Representation>{x.Split(':')[1]}</Representation></Representations></SegmentDefinition>"))
				+ "</SegmentDefinitions></CharacterDefinitionTable>"
				+ "<NaturalClasses><FeatureNaturalClass id=\"ncAny\"><Name>Any</Name></FeatureNaturalClass>"
				+ "<SegmentNaturalClass id=\"ncC\"><Name>C</Name><Segment segment=\"cK\"/><Segment segment=\"cT\"/></SegmentNaturalClass></NaturalClasses>"
				+ (phonologicalRules == "" ? "" : $"<PhonologicalRuleDefinitions>{phonologicalRules}</PhonologicalRuleDefinitions>")
				+ $"<Strata><Stratum characterDefinitionTable=\"t1\" morphologicalRuleOrder=\"unordered\"{(phonologicalRuleIds == null ? "" : $" phonologicalRules=\"{phonologicalRuleIds}\"")}><Name>{mainName}</Name>"
				+ $"<MorphologicalRuleDefinitions>{rules}</MorphologicalRuleDefinitions>"
				+ $"<AffixTemplates><AffixTemplate requiredPartsOfSpeech=\"posN\"><Name>tmpl</Name><Slot optional=\"true\" morphologicalRules=\"{string.Join(" ", slotRules)}\"><Name>slot1</Name></Slot></AffixTemplate></AffixTemplates>"
				+ "<LexicalEntries><LexicalEntry id=\"eMoki\" partOfSpeech=\"posN\"><Allomorphs><Allomorph id=\"aMoki\"><PhoneticShape>moki</PhoneticShape></Allomorph></Allomorphs><MorphemeId>MOKI</MorphemeId></LexicalEntry></LexicalEntries>"
				+ "</Stratum>" + clitics + "</Strata></Language></HermitCrabInput>";
		}

		// ---- check plumbing ----

		internal static GrammarModel Accept(string label, string xml, Func<bool> guessingOn = null)
		{
			try
			{
				var model = GrammarParser.Parse(XDocument.Parse(xml), guessingOn);
				Console.WriteLine($"ok   {label}");
				return model;
			}
			catch (GrammarAuthorException ex)
			{
				Fail($"{label}: expected accept, refused: {ex.Message}");
				return null;
			}
		}

		internal static string Refuse(string label, string xml)
		{
			try
			{
				GrammarParser.Parse(XDocument.Parse(xml));
			}
			catch (GrammarAuthorException ex)
			{
				Console.WriteLine($"ok   {label} (refused: {ex.Message.Substring(0, Math.Min(110, ex.Message.Length))}...)");
				return ex.Message;
			}
			Fail($"{label}: expected a refusal, the grammar was accepted");
			return "";
		}

		internal static void RefuseNaming(string label, string xml, params string[] fragments)
		{
			var message = Refuse(label, xml);
			foreach (var fragment in fragments)
				Check($"{label}: message names \"{fragment}\"", message.Contains(fragment));
		}

		private static EnvironmentModel OnlyEnvironment(GrammarModel model, string subruleId)
		{
			var subrule = model?.MorphologicalRules.Values.SelectMany(r => r.Subrules).First(s => s.Id == subruleId);
			if (subrule == null || subrule.RequiredEnvironments.Count != 1)
			{
				Fail($"{subruleId}: expected exactly one environment, found {subrule?.RequiredEnvironments.Count}");
				return new EnvironmentModel();
			}
			return subrule.RequiredEnvironments[0];
		}

		internal static void Check(string label, bool condition)
		{
			if (condition)
				Console.WriteLine($"ok   {label}");
			else
				Fail(label);
		}

		internal static void Fail(string message)
		{
			_failures++;
			Console.Error.WriteLine($"FAIL {message}");
		}
	}
}
