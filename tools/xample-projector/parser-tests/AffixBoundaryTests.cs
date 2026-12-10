using System;
using System.Collections.Generic;
using System.Xml.Linq;

namespace XampleProjector
{
	/// <summary>The one morph boundary HCLoader adds to an affix form (HCLoader.cs:1623, 1649): author strips the fixture's own, parity compares the text exactly.</summary>
	internal static class AffixBoundaryTests
	{
		internal static void Run()
		{
			ParserShapeTests.Check("suffix fixture shape +a is authored as the form a", AffixBoundary.Form("+a", false, "r") == "a");
			ParserShapeTests.Check("suffix fixture shape a is authored as a", AffixBoundary.Form("a", false, "r") == "a");
			ParserShapeTests.Check("prefix fixture shape x+ is authored as the form x", AffixBoundary.Form("x+", true, "r") == "x");
			ParserShapeTests.Check("prefix fixture shape x is authored as x", AffixBoundary.Form("x", true, "r") == "x");
			ParserShapeTests.Check("projected suffix text is +a for +a and for a", AffixBoundary.Projected("+a", false, "r") == "+a" && AffixBoundary.Projected("a", false, "r") == "+a");
			ParserShapeTests.Check("projected prefix text is x+ for x+ and for x", AffixBoundary.Projected("x+", true, "r") == "x+" && AffixBoundary.Projected("x", true, "r") == "x+");
			ParserShapeTests.Check("a null-morph prefix ^0+ is authored as ^0 and projects back to ^0+ (HCLoader.cs:1649, null boundary 2759)", AffixBoundary.Form("^0+", true, "r") == "^0" && AffixBoundary.Projected("^0+", true, "r") == "^0+");
			ParserShapeTests.Check("a null-morph suffix +^0 is authored as ^0 and projects back to +^0", AffixBoundary.Form("+^0", false, "r") == "^0" && AffixBoundary.Projected("+^0", false, "r") == "+^0");
			ParserShapeTests.Check("a double boundary is not collapsed", Throws(() => AffixBoundary.Form("++a", false, "r")) != null);
			ParserShapeTests.Check("an interior boundary is refused", Throws(() => AffixBoundary.Form("a+b", false, "r")) != null);
			ParserShapeTests.Check("a prefix with a leading boundary is refused", Throws(() => AffixBoundary.Form("+x", true, "r")) != null);
			ParserShapeTests.Check("a boundary-only shape is refused", Throws(() => AffixBoundary.Form("+", false, "r")) != null);

			ParserShapeTests.Accept("suffix shape +a parses", Grammar("+a", false));
			ParserShapeTests.Accept("prefix shape x+ parses", Grammar("x+", true));
			var message = ParserShapeTests.Refuse("suffix shape with an interior boundary is refused at parse", Grammar("a+b", false));
			ParserShapeTests.Check("interior-boundary refusal names HCLoader and the shape", message.Contains("a+b") && message.Contains("HCLoader.cs"));
			ParserShapeTests.Refuse("suffix shape with a doubled boundary is refused at parse", Grammar("++a", false));

			var grammar = ParserShapeTests.Accept("suffix grammar parses", Grammar("+a", false));
			var other = ParserShapeTests.Accept("bare suffix grammar parses", Grammar("a", false));
			ParserShapeTests.Check("parity passes when the projection carries +a", Mismatch(Hc("+a"), grammar) == null && Mismatch(Hc("+a"), other) == null);
			var doubled = Mismatch(Hc("++a"), grammar);
			ParserShapeTests.Check("parity fails on a doubled boundary even though counts match", doubled != null && doubled.Contains("++a") && doubled.Contains("\"+a\""));
			ParserShapeTests.Check("parity fails on a missing boundary", Mismatch(Hc("a"), grammar) != null);
			var prefix = ParserShapeTests.Accept("prefix grammar parses", Grammar("x+", true));
			ParserShapeTests.Check("parity passes a prefix as x+ and fails x++", Mismatch(Hc("x+"), prefix) == null && Mismatch(Hc("x++"), prefix) != null);
		}

		private static string Grammar(string shape, bool prefix) =>
			ParserShapeTests.Grammar(ParserShapeTests.SlotRule("mrAff", "posN", "", shape, ParserShapeTests.AnyStem("s1"), prefix));

		private static XDocument Hc(string insert) =>
			new XDocument(new XElement("HermitCrabInput", new XElement("Language", new XElement("Strata", new XElement("Stratum",
				new XElement("MorphologicalRuleDefinitions", new XElement("MorphologicalRule", new XAttribute("id", "r1"), new XElement("Gloss", "MRAFF"),
					new XElement("MorphologicalSubrules", new XElement("MorphologicalSubrule",
						new XElement("MorphologicalOutput", new XElement("InsertSegments", new XElement("PhoneticShape", insert))))))))))));

		private static string Mismatch(XDocument hc, GrammarModel grammar)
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

		private static string Throws(Action action)
		{
			try
			{
				action();
				return null;
			}
			catch (GrammarAuthorException ex)
			{
				return ex.Message;
			}
		}
	}
}
