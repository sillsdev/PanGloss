using System;
using System.Collections.Generic;

namespace XampleProjector
{
	/// <summary>Tests that author refuses omitted --variant-of, --msa-copies, and --env-copies flags.</summary>
	internal static class CopyFlagGuardTests
	{
		private static readonly IReadOnlyList<IReadOnlyList<string>> NoGroups = Array.Empty<IReadOnlyList<string>>();
		private static readonly IReadOnlyDictionary<string, string> NoVariants = new Dictionary<string, string>();

		internal static void Run()
		{
			MissingVariantOfRefusedAndAcceptedWhenPassed();
			PartialVariantOfRefused();
			MissingStemMsaCopiesRefusedAndAcceptedWhenPassed();
			MissingStemMsaCopiesFromMorphemeRule();
			VariantAllomorphSharesMsaCopyOwner();
			VariantAllomorphsWithDifferentOwnerShapesNotRefused();
			MissingVariantMainMsaCopiesRefusedAndAcceptedWhenPassed();
			ReversedVariantOrderSuggestsDocumentOrderMsaCopies();
			SamePosMainsWithCollidingVariantShapeNotRefused();
			MissingAffixMsaCopiesRefusedAndAcceptedWhenPassed();
			MissingAffixMsaCopiesFromMorphemeRule();
			MissingEnvCopiesRefusedAndAcceptedWhenPassed();
			DistinctHomophonesAndDistinctAllomorphsNotRefused();
			DistinctNaryCoOccurrenceRulesNotRefused();
		}

		private static string StemXml(string id, string pos, string alloId, string shape, string mid) =>
			$"<LexicalEntry id=\"{id}\" partOfSpeech=\"{pos}\"><Allomorphs><Allomorph id=\"{alloId}\"><PhoneticShape>{shape}</PhoneticShape></Allomorph></Allomorphs><MorphemeId>{mid}</MorphemeId></LexicalEntry>";

		private static string WithEntriesAndRules(string extraEntries, string rules = "", string alloCoOccur = "", string morphCoOccur = "", bool twoSlots = false)
		{
			var ruleBlock = string.IsNullOrEmpty(rules) ? ParserShapeTests.SlotRule("mrTa", "posV", "", "ta", ParserShapeTests.AnyStem("sTa"), prefix: true) : rules;
			var xml = ParserShapeTests.Grammar(ruleBlock)
				.Replace("</LexicalEntries>", extraEntries + "</LexicalEntries>");
			if (twoSlots)
			{
				xml = xml.Replace(
					"<Slot optional=\"true\" morphologicalRules=\"mrTa1 mrTa2\"><Name>slot1</Name></Slot>",
					"<Slot optional=\"true\" morphologicalRules=\"mrTa1\"><Name>slot1</Name></Slot><Slot optional=\"true\" morphologicalRules=\"mrTa2\"><Name>slot2</Name></Slot>");
			}
			var extras = "";
			if (!string.IsNullOrEmpty(morphCoOccur))
				extras += $"<MorphemeCoOccurrenceRules>{morphCoOccur}</MorphemeCoOccurrenceRules>";
			if (!string.IsNullOrEmpty(alloCoOccur))
				extras += $"<AllomorphCoOccurrenceRules>{alloCoOccur}</AllomorphCoOccurrenceRules>";
			return xml.Replace("</Language>", extras + "</Language>");
		}

		private static string ExpectRefusal(string label, GrammarModel g, IReadOnlyList<IReadOnlyList<string>> msa, IReadOnlyDictionary<string, string> variants, IReadOnlyList<IReadOnlyList<string>> envs, params string[] fragments)
		{
			try
			{
				CopyFlagGuards.RefuseMissingFlags(g, msa, variants, envs);
			}
			catch (GrammarAuthorException ex)
			{
				foreach (var f in fragments)
					ParserShapeTests.Check($"{label}: message names \"{f}\"", ex.Message.Contains(f));
				return ex.Message;
			}
			ParserShapeTests.Fail($"{label}: expected refusal, but flags were accepted");
			return "";
		}

		private static void ExpectAccept(string label, GrammarModel g, IReadOnlyList<IReadOnlyList<string>> msa, IReadOnlyDictionary<string, string> variants, IReadOnlyList<IReadOnlyList<string>> envs)
		{
			try
			{
				CopyFlagGuards.RefuseMissingFlags(g, msa, variants, envs);
				ParserShapeTests.Check(label, true);
			}
			catch (GrammarAuthorException ex)
			{
				ParserShapeTests.Fail($"{label}: expected accept, refused: {ex.Message}");
			}
		}

		private static void MissingVariantOfRefusedAndAcceptedWhenPassed()
		{
			var g = ParserShapeTests.Accept("variant-of test grammar parses",
				WithEntriesAndRules(StemXml("eKa", "posV", "aKa", "ka", "KA") + StemXml("eKi", "posV", "aKi", "ki", "KA")));
			ExpectRefusal("missing --variant-of", g, NoGroups, NoVariants, NoGroups, "--variant-of", "eKa", "eKi", "KA", "posV");
			ExpectAccept("supplied --variant-of accepted", g, NoGroups, new Dictionary<string, string> { ["eKi"] = "eKa" }, NoGroups);
		}

		private static void PartialVariantOfRefused()
		{
			var g = ParserShapeTests.Accept("three-entry variant group parses",
				WithEntriesAndRules(
					StemXml("eKa", "posV", "aKa", "ka", "KA")
					+ StemXml("eKi", "posV", "aKi", "ki", "KA")
					+ StemXml("eKo", "posV", "aKo", "ko", "KA")));
			ExpectRefusal("partial --variant-of", g, NoGroups, new Dictionary<string, string> { ["eKi"] = "eKa" }, NoGroups, "--variant-of", "eKa", "eKo");
			ExpectAccept("all --variant-of supplied", g, NoGroups, new Dictionary<string, string> { ["eKi"] = "eKa", ["eKo"] = "eKa" }, NoGroups);
		}

		private static void MissingStemMsaCopiesRefusedAndAcceptedWhenPassed()
		{
			var entries = StemXml("eKaV", "posV", "aKaV", "ka", "KAV") + StemXml("eKaN", "posN", "aKaN", "ka", "KAN");
			var coOccur =
				"<AllomorphCoOccurrenceRule type=\"exclude\" primaryAllomorph=\"submrTa\" otherAllomorphs=\"aKaV\" adjacency=\"anywhere\"/>"
				+ "<AllomorphCoOccurrenceRule type=\"exclude\" primaryAllomorph=\"submrTa\" otherAllomorphs=\"aKaN\" adjacency=\"anywhere\"/>";
			var g = ParserShapeTests.Accept("stem msa-copies grammar parses", WithEntriesAndRules(entries, alloCoOccur: coOccur));
			ExpectRefusal("missing stem --msa-copies", g, NoGroups, NoVariants, NoGroups, "--msa-copies", "eKaV", "eKaN", "ka");
			ExpectAccept("supplied stem --msa-copies accepted", g, new[] { new[] { "eKaV", "eKaN" } }, NoVariants, NoGroups);
		}

		private static void MissingStemMsaCopiesFromMorphemeRule()
		{
			var entries = StemXml("eKaV", "posV", "aKaV", "ka", "KAV") + StemXml("eKaN", "posN", "aKaN", "ka", "KAN");
			var morphCoOccur =
				"<MorphemeCoOccurrenceRule type=\"exclude\" primaryMorpheme=\"mrTa\" otherMorphemes=\"eKaV\" adjacency=\"anywhere\"/>"
				+ "<MorphemeCoOccurrenceRule type=\"exclude\" primaryMorpheme=\"mrTa\" otherMorphemes=\"eKaN\" adjacency=\"anywhere\"/>";
			var g = ParserShapeTests.Accept("stem morph-rule msa-copies grammar parses", WithEntriesAndRules(entries, morphCoOccur: morphCoOccur));
			ExpectRefusal("missing stem --msa-copies (morpheme rule)", g, NoGroups, NoVariants, NoGroups, "--msa-copies", "eKaV,eKaN", "ka");
			ExpectAccept("supplied stem --msa-copies (morpheme rule) accepted", g, new[] { new[] { "eKaV", "eKaN" } }, NoVariants, NoGroups);
		}

		private static void VariantAllomorphSharesMsaCopyOwner()
		{
			var entries =
				StemXml("eKaV", "posV", "aKaV", "ka", "KAV")
				+ StemXml("eKaN", "posN", "aKaN", "ka", "KAN")
				+ StemXml("eKiV", "posV", "aKiV", "ki", "KAV")
				+ StemXml("eKiN", "posN", "aKiN", "ki", "KAN");
			var coOccur =
				"<AllomorphCoOccurrenceRule type=\"exclude\" primaryAllomorph=\"aKiV\" otherAllomorphs=\"submrTa\" adjacency=\"anywhere\"/>"
				+ "<AllomorphCoOccurrenceRule type=\"exclude\" primaryAllomorph=\"aKiN\" otherAllomorphs=\"submrTa\" adjacency=\"anywhere\"/>";
			var g = ParserShapeTests.Accept("variant allomorph-control grammar parses", WithEntriesAndRules(entries, alloCoOccur: coOccur));
			var variants = new Dictionary<string, string> { ["eKiV"] = "eKaV", ["eKiN"] = "eKaN" };
			ExpectRefusal("variant allomorph with missing main --msa-copies", g, NoGroups, variants, NoGroups, "--msa-copies", "eKaV,eKaN");
			ExpectAccept("variant allomorph with main --msa-copies accepted", g, new[] { new[] { "eKaV", "eKaN" } }, variants, NoGroups);
		}

		private static void VariantAllomorphsWithDifferentOwnerShapesNotRefused()
		{
			var entries =
				StemXml("eMaV", "posV", "aMaV", "ma", "MAV")
				+ StemXml("eKaN", "posN", "aKaN", "ka", "KAN")
				+ StemXml("eKiV", "posV", "aKiV", "ki", "MAV")
				+ StemXml("eKiN", "posN", "aKiN", "ki", "KAN");
			var coOccur =
				"<AllomorphCoOccurrenceRule type=\"exclude\" primaryAllomorph=\"aKiV\" otherAllomorphs=\"submrTa\" adjacency=\"anywhere\"/>"
				+ "<AllomorphCoOccurrenceRule type=\"exclude\" primaryAllomorph=\"aKiN\" otherAllomorphs=\"submrTa\" adjacency=\"anywhere\"/>";
			var g = ParserShapeTests.Accept("different-shape owner variant grammar parses", WithEntriesAndRules(entries, alloCoOccur: coOccur));
			var variants = new Dictionary<string, string> { ["eKiV"] = "eMaV", ["eKiN"] = "eKaN" };
			ExpectAccept("variant allomorphs with different owner shapes not refused", g, NoGroups, variants, NoGroups);
		}

		private static void MissingVariantMainMsaCopiesRefusedAndAcceptedWhenPassed()
		{
			var entries =
				StemXml("eKaV", "posV", "aKaV", "ka", "KAV")
				+ StemXml("eKaN", "posN", "aKaN", "ka", "KAN")
				+ StemXml("eKiV", "posV", "aKiV", "ki", "KAV")
				+ StemXml("eKiN", "posN", "aKiN", "ki", "KAN");
			var g = ParserShapeTests.Accept("variant main msa-copies grammar parses", WithEntriesAndRules(entries));
			var variants = new Dictionary<string, string> { ["eKiV"] = "eKaV", ["eKiN"] = "eKaN" };
			ExpectRefusal("missing main --msa-copies for shared variant", g, NoGroups, variants, NoGroups, "--msa-copies", "eKaV,eKaN", "eKiV", "eKiN");
			ExpectAccept("supplied main --msa-copies for shared variant accepted", g, new[] { new[] { "eKaV", "eKaN" } }, variants, NoGroups);
		}

		private static void ReversedVariantOrderSuggestsDocumentOrderMsaCopies()
		{
			var entries =
				StemXml("eKaV", "posV", "aKaV", "ka", "KAV")
				+ StemXml("eKaN", "posN", "aKaN", "ka", "KAN")
				+ StemXml("eKiN", "posN", "aKiN", "ki", "KAN")
				+ StemXml("eKiV", "posV", "aKiV", "ki", "KAV");
			var reversedVariants = new Dictionary<string, string> { ["eKiN"] = "eKaN", ["eKiV"] = "eKaV" };

			var gNoRule = ParserShapeTests.Accept("reversed variant main msa-copies grammar parses", WithEntriesAndRules(entries));
			ExpectRefusal("reversed --variant-of suggests document-order mains", gNoRule, NoGroups, reversedVariants, NoGroups, "--msa-copies eKaV,eKaN");
			ExpectAccept("reversed --variant-of accepts document-order mains", gNoRule, new[] { new[] { "eKaV", "eKaN" } }, reversedVariants, NoGroups);

			var coOccur =
				"<AllomorphCoOccurrenceRule type=\"exclude\" primaryAllomorph=\"aKiN\" otherAllomorphs=\"submrTa\" adjacency=\"anywhere\"/>"
				+ "<AllomorphCoOccurrenceRule type=\"exclude\" primaryAllomorph=\"aKiV\" otherAllomorphs=\"submrTa\" adjacency=\"anywhere\"/>";
			var gWithRule = ParserShapeTests.Accept("reversed variant stem msa-copies grammar parses", WithEntriesAndRules(entries, alloCoOccur: coOccur));
			ExpectRefusal("reversed variant declaration order suggests document-order owners", gWithRule, NoGroups, reversedVariants, NoGroups, "--msa-copies eKaV,eKaN");
			ExpectAccept("reversed variant declaration order accepts document-order owners", gWithRule, new[] { new[] { "eKaV", "eKaN" } }, reversedVariants, NoGroups);
		}

		private static void SamePosMainsWithCollidingVariantShapeNotRefused()
		{
			var entries =
				StemXml("eKa1", "posV", "aKa1", "ka", "KA1")
				+ StemXml("eKa2", "posV", "aKa2", "ka", "KA2")
				+ StemXml("eKi1", "posV", "aKi1", "ki", "KA1")
				+ StemXml("eKi2", "posV", "aKi2", "ki", "KA2");
			var g = ParserShapeTests.Accept("same-POS colliding variant grammar parses", WithEntriesAndRules(entries));
			var variants = new Dictionary<string, string> { ["eKi1"] = "eKa1", ["eKi2"] = "eKa2" };
			ExpectAccept("same-POS mains with colliding variant shapes not refused", g, NoGroups, variants, NoGroups);
		}

		private static void MissingAffixMsaCopiesRefusedAndAcceptedWhenPassed()
		{
			var rules =
				ParserShapeTests.SlotRule("mrTa1", "posV", "", "ta", ParserShapeTests.AnyStem("sTa1"), prefix: true)
				+ ParserShapeTests.SlotRule("mrTa2", "posV", "", "ta", ParserShapeTests.AnyStem("sTa2"), prefix: true);
			var coOccur =
				"<AllomorphCoOccurrenceRule type=\"exclude\" primaryAllomorph=\"submrTa1\" otherAllomorphs=\"aKa\" adjacency=\"anywhere\"/>"
				+ "<AllomorphCoOccurrenceRule type=\"exclude\" primaryAllomorph=\"submrTa2\" otherAllomorphs=\"aKa\" adjacency=\"anywhere\"/>";
			var g = ParserShapeTests.Accept("affix msa-copies grammar parses", WithEntriesAndRules(StemXml("eKa", "posV", "aKa", "ka", "KA"), rules, coOccur));
			ExpectRefusal("missing affix --msa-copies", g, NoGroups, NoVariants, NoGroups, "--msa-copies", "mrTa1", "mrTa2");
			ExpectAccept("supplied affix --msa-copies accepted", g, new[] { new[] { "mrTa1", "mrTa2" } }, NoVariants, NoGroups);

			var twoSlot = ParserShapeTests.Accept("two-slot same-shape rules parse", WithEntriesAndRules(StemXml("eKa", "posV", "aKa", "ka", "KA"), rules, coOccur, twoSlots: true));
			ExpectAccept("two distinct slots with same shape not refused", twoSlot, NoGroups, NoVariants, NoGroups);
		}

		private static void MissingAffixMsaCopiesFromMorphemeRule()
		{
			var rules =
				ParserShapeTests.SlotRule("mrTa1", "posV", "", "ta", ParserShapeTests.AnyStem("sTa1"), prefix: true)
				+ ParserShapeTests.SlotRule("mrTa2", "posV", "", "ta", ParserShapeTests.AnyStem("sTa2"), prefix: true);
			var morphCoOccur =
				"<MorphemeCoOccurrenceRule type=\"exclude\" primaryMorpheme=\"mrTa1\" otherMorphemes=\"eKa\" adjacency=\"anywhere\"/>"
				+ "<MorphemeCoOccurrenceRule type=\"exclude\" primaryMorpheme=\"mrTa2\" otherMorphemes=\"eKa\" adjacency=\"anywhere\"/>";
			var g = ParserShapeTests.Accept("affix morph-rule msa-copies grammar parses", WithEntriesAndRules(StemXml("eKa", "posV", "aKa", "ka", "KA"), rules, morphCoOccur: morphCoOccur));
			ExpectRefusal("missing affix --msa-copies (morpheme rule)", g, NoGroups, NoVariants, NoGroups, "--msa-copies", "mrTa1,mrTa2");
			ExpectAccept("supplied affix --msa-copies (morpheme rule) accepted", g, new[] { new[] { "mrTa1", "mrTa2" } }, NoVariants, NoGroups);
		}

		private static void MissingEnvCopiesRefusedAndAcceptedWhenPassed()
		{
			var rules =
				"<MorphologicalRule id=\"mrTa\" requiredPartsOfSpeech=\"posV\"><Name>mrTa</Name><MorphologicalSubrules>"
				+ "<MorphologicalSubrule id=\"subTaA\"><MorphologicalInput>" + ParserShapeTests.AnyStem("sA") + "</MorphologicalInput>"
				+ "<MorphologicalOutput><InsertSegments><PhoneticShape>ta</PhoneticShape></InsertSegments><CopyFromInput index=\"sA\"/></MorphologicalOutput>"
				+ "<RequiredEnvironments><Environment><LeftEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment=\"cA\"/></PhoneticSequence></PhoneticTemplate></LeftEnvironment></Environment></RequiredEnvironments>"
				+ "</MorphologicalSubrule>"
				+ "<MorphologicalSubrule id=\"subTaB\"><MorphologicalInput><PhoneticSequence id=\"sB\"><SimpleContext naturalClass=\"ncC\"/><OptionalSegmentSequence min=\"0\" max=\"-1\"><SimpleContext naturalClass=\"ncAny\"/></OptionalSegmentSequence></PhoneticSequence></MorphologicalInput>"
				+ "<MorphologicalOutput><InsertSegments><PhoneticShape>ta</PhoneticShape></InsertSegments><CopyFromInput index=\"sB\"/></MorphologicalOutput>"
				+ "</MorphologicalSubrule></MorphologicalSubrules><MorphemeId>TA</MorphemeId></MorphologicalRule>";
			var coOccur =
				"<AllomorphCoOccurrenceRule type=\"exclude\" primaryAllomorph=\"subTaA\" otherAllomorphs=\"aKa\" adjacency=\"anywhere\"/>"
				+ "<AllomorphCoOccurrenceRule type=\"exclude\" primaryAllomorph=\"subTaB\" otherAllomorphs=\"aKa\" adjacency=\"anywhere\"/>";
			var g = ParserShapeTests.Accept("env-copies grammar parses", WithEntriesAndRules(StemXml("eKa", "posV", "aKa", "ka", "KA"), rules, coOccur));
			ExpectRefusal("missing --env-copies", g, NoGroups, NoVariants, NoGroups, "--env-copies", "mrTa", "subTaA", "subTaB");
			ExpectAccept("supplied --env-copies accepted", g, NoGroups, NoVariants, new[] { new[] { "subTaA", "subTaB" } });
		}

		private static void DistinctHomophonesAndDistinctAllomorphsNotRefused()
		{
			var homophones = ParserShapeTests.Accept("ordinary homophones parse",
				WithEntriesAndRules(StemXml("eKaV", "posV", "aKaV", "ka", "KAV") + StemXml("eKaN", "posN", "aKaN", "ka", "KAN")));
			ExpectAccept("ordinary homophones without co-occurrence rules not refused", homophones, NoGroups, NoVariants, NoGroups);

			var rules =
				"<MorphologicalRule id=\"mrTa\" requiredPartsOfSpeech=\"posV\"><Name>mrTa</Name><MorphologicalSubrules>"
				+ "<MorphologicalSubrule id=\"subTaA\"><MorphologicalInput>" + ParserShapeTests.AnyStem("sA") + "</MorphologicalInput>"
				+ "<MorphologicalOutput><InsertSegments><PhoneticShape>ta</PhoneticShape></InsertSegments><CopyFromInput index=\"sA\"/></MorphologicalOutput></MorphologicalSubrule>"
				+ "<MorphologicalSubrule id=\"subTaB\"><MorphologicalInput>" + ParserShapeTests.AnyStem("sB") + "</MorphologicalInput>"
				+ "<MorphologicalOutput><InsertSegments><PhoneticShape>ta</PhoneticShape></InsertSegments><CopyFromInput index=\"sB\"/></MorphologicalOutput></MorphologicalSubrule>"
				+ "</MorphologicalSubrules><MorphemeId>TA</MorphemeId></MorphologicalRule>";
			var coOccur =
				"<AllomorphCoOccurrenceRule type=\"exclude\" primaryAllomorph=\"subTaA\" otherAllomorphs=\"aKa\" adjacency=\"anywhere\"/>"
				+ "<AllomorphCoOccurrenceRule type=\"exclude\" primaryAllomorph=\"subTaB\" otherAllomorphs=\"aKo\" adjacency=\"anywhere\"/>";
			var distinctAllos = ParserShapeTests.Accept("distinct same-shape allomorphs parse",
				WithEntriesAndRules(StemXml("eKa", "posV", "aKa", "ka", "KA") + StemXml("eKo", "posV", "aKo", "ko", "KO"), rules, coOccur));
			ExpectAccept("distinct same-shape allomorphs with different exclusions not refused", distinctAllos, NoGroups, NoVariants, NoGroups);
		}

		private static void DistinctNaryCoOccurrenceRulesNotRefused()
		{
			var entries =
				StemXml("eX", "posV", "aX", "ka", "KX")
				+ StemXml("eY", "posV", "aY", "ko", "KY")
				+ StemXml("eZ", "posV", "aZ", "ki", "KZ");
			var rules =
				ParserShapeTests.SlotRule("mrTa1", "posV", "", "ta", ParserShapeTests.AnyStem("sTa1"), prefix: true)
				+ ParserShapeTests.SlotRule("mrTa2", "posV", "", "ta", ParserShapeTests.AnyStem("sTa2"), prefix: true);

			var distinctMorph =
				"<MorphemeCoOccurrenceRule type=\"exclude\" primaryMorpheme=\"eX\" otherMorphemes=\"mrTa1 eY\" adjacency=\"anywhere\"/>"
				+ "<MorphemeCoOccurrenceRule type=\"exclude\" primaryMorpheme=\"eX\" otherMorphemes=\"mrTa2 eZ\" adjacency=\"anywhere\"/>";
			var gMorph = ParserShapeTests.Accept("distinct N-ary morpheme rules parse", WithEntriesAndRules(entries, rules, morphCoOccur: distinctMorph));
			ExpectAccept("distinct N-ary morpheme rules not refused", gMorph, NoGroups, NoVariants, NoGroups);

			var distinctAllo =
				"<AllomorphCoOccurrenceRule type=\"exclude\" primaryAllomorph=\"aX\" otherAllomorphs=\"submrTa1 aY\" adjacency=\"anywhere\"/>"
				+ "<AllomorphCoOccurrenceRule type=\"exclude\" primaryAllomorph=\"aX\" otherAllomorphs=\"submrTa2 aZ\" adjacency=\"anywhere\"/>";
			var gAllo = ParserShapeTests.Accept("distinct N-ary allomorph rules parse", WithEntriesAndRules(entries, rules, alloCoOccur: distinctAllo));
			ExpectAccept("distinct N-ary allomorph rules not refused", gAllo, NoGroups, NoVariants, NoGroups);

			var sameSiblingMorph =
				"<MorphemeCoOccurrenceRule type=\"exclude\" primaryMorpheme=\"eX\" otherMorphemes=\"mrTa1 eY\" adjacency=\"anywhere\"/>"
				+ "<MorphemeCoOccurrenceRule type=\"exclude\" primaryMorpheme=\"eX\" otherMorphemes=\"mrTa2 eY\" adjacency=\"anywhere\"/>";
			var gSame = ParserShapeTests.Accept("identical-sibling N-ary morpheme rules parse", WithEntriesAndRules(entries, rules, morphCoOccur: sameSiblingMorph));
			ExpectRefusal("identical-sibling N-ary morpheme rules still refused", gSame, NoGroups, NoVariants, NoGroups, "--msa-copies mrTa1,mrTa2");
		}
	}
}
