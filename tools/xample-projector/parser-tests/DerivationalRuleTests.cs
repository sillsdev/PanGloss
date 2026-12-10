using System;
using System.Collections.Generic;
using System.Linq;
using System.Xml.Linq;

namespace XampleProjector
{
	/// <summary>
	/// A rule no template slot names is authored as a derivational affix and verified against the HC XML's Morphology rule list (#1100).
	/// The grammars and forms are invented.
	/// </summary>
	internal static class DerivationalRuleTests
	{
		internal static void Run()
		{
			var slotRule = ParserShapeTests.SlotRule("mrPlu", "posN", "", "plu", ParserShapeTests.AnyStem("s1"));
			string Derivational(string id, string requiredPos, string outputAttribute, string shape, bool prefix = false) =>
				ParserShapeTests.SlotRule(id, requiredPos, outputAttribute, shape, ParserShapeTests.AnyStem("d" + id), prefix);
			var verbalizer = Derivational("mrVrb", "posN", " outputPartOfSpeech=\"posV\"", "ka");

			var accepted = ParserShapeTests.Accept("deriv: an unslotted listed rule with a part-of-speech change", Grammar(slotRule, verbalizer, "mrVrb"));
			ParserShapeTests.Check("deriv: the unslotted rule is derivational and the slotted one is not",
				accepted != null && accepted.MorphologicalRules["mrVrb"].IsDerivational && !accepted.MorphologicalRules["mrPlu"].IsDerivational);
			ParserShapeTests.Check("deriv: its From and To parts of speech are kept",
				accepted != null && accepted.MorphologicalRules["mrVrb"].RequiredPartOfSpeechId == "posN" && accepted.MorphologicalRules["mrVrb"].OutputPartOfSpeechId == "posV");

			var same = ParserShapeTests.Accept("deriv: output equal to required", Grammar(slotRule, Derivational("mrNn", "posN", " outputPartOfSpeech=\"posN\"", "ka"), "mrNn"));
			ParserShapeTests.Check("deriv: the equal output is kept", same != null && same.MorphologicalRules["mrNn"].OutputPartOfSpeechId == "posN");
			var noPos = ParserShapeTests.Accept("deriv: no required part of speech (From none)", Grammar(slotRule, Derivational("mrAny", "", " outputPartOfSpeech=\"posV\"", "ka").Replace(" requiredPartsOfSpeech=\"\"", ""), "mrAny"));
			ParserShapeTests.Check("deriv: an absent From stays null", noPos != null && noPos.MorphologicalRules["mrAny"].RequiredPartOfSpeechId == null);
			ParserShapeTests.Accept("deriv: a prefix", Grammar(slotRule, Derivational("mrPre", "posN", " outputPartOfSpeech=\"posV\"", "mo", prefix: true), "mrPre"));
			ParserShapeTests.Accept("deriv: two unslotted rules", Grammar(slotRule, verbalizer + Derivational("mrAdj", "posV", " outputPartOfSpeech=\"posN\"", "ti"), "mrAdj mrVrb"));
			ParserShapeTests.Accept("deriv: a grammar with no template at all", Grammar("", verbalizer, "mrVrb", noTemplate: true));

			ParserShapeTests.RefuseNaming("deriv: an unslotted rule the stratum does not list", Grammar(slotRule, verbalizer, ""), "mrVrb", "not listed in the Stratum's morphologicalRules");
			ParserShapeTests.RefuseNaming("deriv: a slotted rule still cannot change the part of speech", Grammar(Derivational("mrBad", "posN", " outputPartOfSpeech=\"posV\"", "ka"), "", ""), "mrBad", "inflectional affix cannot change the part of speech");
			ParserShapeTests.RefuseNaming("deriv: an unslotted partial rule", Grammar(slotRule, verbalizer.Replace("<MorphologicalRule id=\"mrVrb\"", "<MorphologicalRule id=\"mrVrb\" partial=\"true\""), "mrVrb"), "mrVrb", "partial");
			var circumfixRule = "<MorphologicalRule id=\"mrCirc\" requiredPartsOfSpeech=\"posN\"><Name>mrCirc</Name><MorphologicalSubrules><MorphologicalSubrule id=\"subCirc\"><MorphologicalInput>" + ParserShapeTests.AnyStem("dc")
				+ "</MorphologicalInput><MorphologicalOutput><InsertSegments><PhoneticShape>mo</PhoneticShape></InsertSegments><CopyFromInput index=\"dc\"/><InsertSegments><PhoneticShape>ka</PhoneticShape></InsertSegments></MorphologicalOutput></MorphologicalSubrule></MorphologicalSubrules><MorphemeId>CIRC</MorphemeId></MorphologicalRule>";
			ParserShapeTests.RefuseNaming("deriv: an unslotted circumfix", Grammar(slotRule, circumfixRule, "mrCirc"), "mrCirc", "circumfix");

			var ordered = Grammar(slotRule, verbalizer, "mrVrb").Replace("morphologicalRuleOrder=\"unordered\"", "morphologicalRuleOrder=\"linear\"");
			ParserShapeTests.RefuseNaming("deriv: an unslotted rule in a stratum that is not unordered", ordered, "mrVrb", "linear", "HCLoader.cs:240");
			ParserShapeTests.Accept("deriv: a slot-only grammar in a linear stratum still parses", ParserShapeTests.Grammar(slotRule).Replace("morphologicalRuleOrder=\"unordered\"", "morphologicalRuleOrder=\"linear\""));

			var posMap = new Dictionary<string, string> { ["posN"] = "N", ["posV"] = "V" };
			var (from, to) = DerivationalRules.PartsOfSpeech(accepted.MorphologicalRules["mrVrb"], posMap);
			ParserShapeTests.Check("deriv author: From and To resolve", from == "N" && to == "V");
			var (noFrom, toOnly) = DerivationalRules.PartsOfSpeech(noPos.MorphologicalRules["mrAny"], posMap);
			ParserShapeTests.Check("deriv author: an absent From is null and To is kept", noFrom == null && toOnly == "V");
			var (slotFrom, slotTo) = DerivationalRules.PartsOfSpeech(accepted.MorphologicalRules["mrPlu"], posMap);
			ParserShapeTests.Check("deriv author: a slot rule has no To", slotFrom == "N" && slotTo == null);
			var copyMessage = "";
			try { DerivationalRules.RefuseCopies(new[] { accepted.MorphologicalRules["mrPlu"], accepted.MorphologicalRules["mrVrb"] }); }
			catch (GrammarAuthorException ex) { copyMessage = ex.Message; }
			ParserShapeTests.Check("deriv author: an --msa-copies group with an unslotted rule is refused naming it", copyMessage.Contains("mrVrb") && copyMessage.Contains("msa-copies"));
			DerivationalRules.RefuseCopies(new[] { accepted.MorphologicalRules["mrPlu"] });

			Parity(accepted);
		}

		/// <summary>One stratum, an optional slotted rule in a template, and unslotted rules listed in the stratum.</summary>
		private static string Grammar(string slotRules, string unslotted, string listed, bool noTemplate = false)
		{
			var xml = ParserShapeTests.Grammar(slotRules + (slotRules == "" ? "" : ""));
			xml = xml.Replace("morphologicalRuleOrder=\"unordered\">", $"morphologicalRuleOrder=\"unordered\"{(listed == "" ? "" : $" morphologicalRules=\"{listed}\"")}>");
			xml = xml.Replace("</MorphologicalRuleDefinitions>", unslotted + "</MorphologicalRuleDefinitions>");
			if (noTemplate)
			{
				var start = xml.IndexOf("<AffixTemplates>", StringComparison.Ordinal);
				var end = xml.IndexOf("</AffixTemplates>", StringComparison.Ordinal) + "</AffixTemplates>".Length;
				xml = xml.Remove(start, end - start);
			}
			return xml;
		}

		// ---- verify-parity: the Morphology stratum's rule list ----

		private static void Parity(GrammarModel grammar)
		{
			if (grammar == null)
				return;
			XDocument Hc(string listed = "r2", string slotted = "r1", bool partial = false, string required = "pN", string output = "pV", string gloss = "MRVRB", bool second = false)
			{
				var derivational = new XElement("MorphologicalRule", new XAttribute("id", "r2"),
					new[] { required == null ? null : new XAttribute("requiredPartsOfSpeech", required), output == null ? null : new XAttribute("outputPartOfSpeech", output), partial ? new XAttribute("partial", "true") : null },
					new XElement("Name", "x"), new XElement("Gloss", gloss));
				var other = new XElement("MorphologicalRule", new XAttribute("id", "r1"), new XElement("Name", "y"), new XElement("Gloss", "MRPLU"));
				var third = new XElement("MorphologicalRule", new XAttribute("id", "r3"), new XAttribute("requiredPartsOfSpeech", "pV"), new XAttribute("outputPartOfSpeech", "pN"), new XElement("Name", "z"), new XElement("Gloss", "MRADJ"));
				return new XDocument(new XElement("HermitCrabInput", new XElement("Language",
					new XElement("PartsOfSpeech", new XElement("PartOfSpeech", new XAttribute("id", "pN"), new XElement("Name", "n")), new XElement("PartOfSpeech", new XAttribute("id", "pV"), new XElement("Name", "v"))),
					new XElement("Strata",
						new XElement("Stratum", new XAttribute("morphologicalRules", listed), new XElement("Name", "Morphology"),
							new XElement("MorphologicalRuleDefinitions", new object[] { other, derivational }.Concat(second ? new object[] { third } : new object[0])),
							new XElement("AffixTemplates", new XElement("AffixTemplate", new XElement("Slot", new XAttribute("morphologicalRules", slotted), new XElement("Name", "s")))))))));
			}

			string Mismatch(XDocument hc, GrammarModel g = null)
			{
				try { DerivationalRuleParity.Check(hc, g ?? grammar, new Dictionary<string, object>()); }
				catch (ParityMismatchException ex) { return ex.Message; }
				return null;
			}

			var report = new Dictionary<string, object>();
			DerivationalRuleParity.Check(Hc(), grammar, report);
			ParserShapeTests.Check("deriv parity: the matching list passes and is counted", (int)report["unslottedRuleCount"] == 1 && (bool)report["unslottedRuleOrderMatchesFixture"]);
			ParserShapeTests.Check("deriv parity: a missing rule fails by count", Mismatch(Hc(listed: "")) is string m1 && m1.Contains("lists 0") && m1.Contains("has 1"));
			ParserShapeTests.Check("deriv parity: an extra listed rule fails by count", Mismatch(Hc(listed: "r2 r1")) is string m2 && m2.Contains("lists 2"));
			ParserShapeTests.Check("deriv parity: a slotted rule listed by the stratum fails", Mismatch(Hc(listed: "r1", slotted: "r1")) is string m3 && m3.Contains("named by a template slot"));
			ParserShapeTests.Check("deriv parity: a partial rule fails", Mismatch(Hc(partial: true)) is string m4 && m4.Contains("partial"));
			ParserShapeTests.Check("deriv parity: the wrong required part of speech fails naming both",
				Mismatch(Hc(required: "pV")) is string m5 && m5.Contains("requiredPartsOfSpeech \"n\"") && m5.Contains("found \"v\""));
			ParserShapeTests.Check("deriv parity: the wrong output part of speech fails", Mismatch(Hc(output: "pN")) is string m6 && m6.Contains("outputPartOfSpeech \"v\""));
			ParserShapeTests.Check("deriv parity: a lost output part of speech fails", Mismatch(Hc(output: null)) is string m7 && m7.Contains("outputPartOfSpeech \"v\"") && m7.Contains("found \"\""));
			ParserShapeTests.Check("deriv parity: a rule whose gloss is not the fixture's fails", Mismatch(Hc(gloss: "other")) is string m8 && m8.Contains("does not trace back"));

			var two = ParserShapeTests.Accept("deriv parity: grammar with two unslotted rules",
				Grammar(ParserShapeTests.SlotRule("mrPlu", "posN", "", "plu", ParserShapeTests.AnyStem("s1")),
					ParserShapeTests.SlotRule("mrVrb", "posN", " outputPartOfSpeech=\"posV\"", "ka", ParserShapeTests.AnyStem("d1"))
					+ ParserShapeTests.SlotRule("mrAdj", "posV", " outputPartOfSpeech=\"posN\"", "ti", ParserShapeTests.AnyStem("d2")), "mrVrb mrAdj"));
			var inOrder = new Dictionary<string, object>();
			DerivationalRuleParity.Check(Hc(listed: "r2 r3", second: true), two, inOrder);
			ParserShapeTests.Check("deriv parity: two rules in the fixture's order", (bool)inOrder["unslottedRuleOrderMatchesFixture"]);
			var swapped = new Dictionary<string, object>();
			DerivationalRuleParity.Check(Hc(listed: "r3 r2", second: true), two, swapped);
			ParserShapeTests.Check("deriv parity: the other order passes but is reported as differing (the stratum is unordered)",
				!(bool)swapped["unslottedRuleOrderMatchesFixture"] && ((List<string>)swapped["unslottedRuleOrder"]).SequenceEqual(new[] { "mrAdj", "mrVrb" }));
		}
	}
}
