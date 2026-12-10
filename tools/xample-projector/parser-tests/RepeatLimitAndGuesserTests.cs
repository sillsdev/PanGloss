namespace XampleProjector
{
	/// <summary>Two grammars that author used to accept and then verify wrong: an affix repeat limit other than 1, and a guesser pattern root. Forms are invented.</summary>
	internal static class RepeatLimitAndGuesserTests
	{
		internal static void Run()
		{
			string Rule(string attribute) => ParserShapeTests.SlotRule("mrPlu", "posN", attribute, "plu", ParserShapeTests.AnyStem("s1"));

			ParserShapeTests.Accept("repeat limit: absent is the default", ParserShapeTests.Grammar(Rule("")));
			ParserShapeTests.Accept("repeat limit: 1 is the default", ParserShapeTests.Grammar(Rule(" multipleApplication=\"1\"")));
			foreach (var value in new[] { "2", "0", "9" })
			{
				ParserShapeTests.RefuseNaming($"repeat limit: {value} is refused",
					ParserShapeTests.Grammar(Rule($" multipleApplication=\"{value}\"")),
					"mrPlu", $"multipleApplication=\"{value}\"", "Why:", "Fix:", "HCLoader.cs:122-123", "AffixProcessRule.cs:28", "#1263");
			}

			const string Entry = "<PhoneticShape>moki</PhoneticShape>";
			var plain = ParserShapeTests.Grammar(Rule(""));
			ParserShapeTests.Check("guesser: the fixture helper carries the entry shape the probes replace", plain.Contains(Entry));
			ParserShapeTests.Accept("guesser: a literal root is accepted", plain);
			foreach (var pattern in new[] { "[Any]*", "[C]+", "mo[C]" })
			{
				var xml = plain.Replace(Entry, $"<PhoneticShape>{pattern}</PhoneticShape>");
				ParserShapeTests.Accept($"guesser: pattern root {pattern} is authored when nothing guesses", xml, () => false);
				var message = Refuse($"guesser: pattern root {pattern} is refused when guessing is on", xml);
				foreach (var fragment in new[] { "eMoki", "aMoki", pattern, "Why:", "Fix:", "no guessing mode", "PROTOCOL.md" })
					ParserShapeTests.Check($"guesser: {pattern} message names \"{fragment}\"", message.Contains(fragment));
			}
			ParserShapeTests.Accept("guesser: a literal root is accepted when guessing is on", plain, guessingOn: () => true);

			ParserShapeTests.Check("marker: absent file text is off", !GuessingMarker.IsOn(null));
			ParserShapeTests.Check("marker: no mention is off", !GuessingMarker.IsOn("language: X\nwords:\n  - word: a\n"));
			ParserShapeTests.Check("marker: a word row guess: true is on", GuessingMarker.IsOn("words:\n  - word: a\n    parses:\n      - signature: s\n        guess: true\n"));
			ParserShapeTests.Check("marker: guess: false is off", !GuessingMarker.IsOn("words:\n  - word: a\n    guess: false\n"));
			ParserShapeTests.Check("marker: morpher GuessRoots true is on", GuessingMarker.IsOn("morpher:\n  GuessRoots: true\nwords:\n"));
			ParserShapeTests.Check("marker: explicit GuessRoots false wins over a word guess", !GuessingMarker.IsOn("morpher:\n  GuessRoots: false\nwords:\n  - word: a\n    guess: true\n"));
			ParserShapeTests.Check("marker: a note mentioning guess is off", !GuessingMarker.IsOn("words:\n  - word: a\n    note: >-\n      the guess is not requested\n"));
			ParserShapeTests.Check("marker: a variant-only GuessRoots true is on", GuessingMarker.IsOn("morpher:\n  MaxRoots: 1\nwords:\n  - word: a\nvariants:\n  - name: v\n    morpher:\n      GuessRoots: true\n"));
			ParserShapeTests.Check("marker: a variant before the default setup does not decide the default", !GuessingMarker.IsOn("variants:\n  - name: v\n    morpher:\n      GuessRoots: false\nmorpher:\n  GuessRoots: false\nwords:\n"));
			ParserShapeTests.Check("marker: a variant GuessRoots false does not turn off a default guess", GuessingMarker.IsOn("variants:\n  - name: v\n    morpher:\n      GuessRoots: false\nwords:\n  - word: a\n    parses:\n      - signature: s\n        guess: true\n"));
			ParserShapeTests.Check("marker: a top-level guess: true after variants is on", GuessingMarker.IsOn("variants:\n  - name: v\nwords:\n  - word: a\n    guess: true\n"));

			// words.yaml beside the grammar: read only when a pattern root asks, and a missing or unreadable file refuses.
			var root = System.IO.Path.Combine(System.IO.Path.GetTempPath(), "guess-marker-" + System.Guid.NewGuid().ToString("N"));
			try
			{
				var grammarPath = System.IO.Path.Combine(root, "grammar.xml");
				var pattern = plain.Replace(Entry, "<PhoneticShape>[Any]*</PhoneticShape>");
				System.IO.Directory.CreateDirectory(root);
				ParserShapeTests.Accept("words: a literal-root grammar never reads a missing words.yaml", plain, GuessingMarker.ForGrammar(grammarPath));
				var missing = ReasonOrEmpty(pattern, GuessingMarker.ForGrammar(grammarPath));
				ParserShapeTests.Check("words: a pattern root with no words.yaml is refused naming the path, Why and Fix", missing.Contains("words.yaml") && missing.Contains("cannot be read") && missing.Contains("Why:") && missing.Contains("Fix:"));
				System.IO.Directory.CreateDirectory(System.IO.Path.Combine(root, "words.yaml"));
				var unreadable = ReasonOrEmpty(pattern, GuessingMarker.ForGrammar(grammarPath));
				ParserShapeTests.Check("words: an unreadable words.yaml is refused, not thrown", unreadable.Contains("cannot be read") && unreadable.Contains("Fix:"));
				System.IO.Directory.Delete(System.IO.Path.Combine(root, "words.yaml"));
				System.IO.File.WriteAllText(System.IO.Path.Combine(root, "words.yaml"), "words:\n  - word: a\n");
				ParserShapeTests.Accept("words: a pattern root with a non-guessing words.yaml is authored", pattern, GuessingMarker.ForGrammar(grammarPath));
				System.IO.File.WriteAllText(System.IO.Path.Combine(root, "words.yaml"), "variants:\n  - name: v\n    morpher:\n      GuessRoots: true\n");
				ParserShapeTests.Check("words: a variant-only GuessRoots refuses the pattern root", ReasonOrEmpty(pattern, GuessingMarker.ForGrammar(grammarPath)).Contains("no guessing mode"));
			}
			finally
			{
				if (System.IO.Directory.Exists(root))
					System.IO.Directory.Delete(root, true);
			}
		}

		private static string ReasonOrEmpty(string xml, System.Func<bool> guessing)
		{
			try
			{
				GrammarParser.Parse(System.Xml.Linq.XDocument.Parse(xml), guessing);
			}
			catch (GrammarAuthorException ex)
			{
				return ex.Message;
			}
			return "";
		}

		private static string Refuse(string label, string xml)
		{
			try
			{
				GrammarParser.Parse(System.Xml.Linq.XDocument.Parse(xml), () => true);
			}
			catch (GrammarAuthorException ex)
			{
				System.Console.WriteLine($"ok   {label}");
				return ex.Message;
			}
			ParserShapeTests.Check($"{label}: expected a refusal", false);
			return "";
		}
	}
}
