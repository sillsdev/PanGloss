using System;
using System.Collections.Generic;
using System.Linq;
using System.Xml.Linq;

namespace XampleProjector
{
	internal sealed class ParityMismatchException : Exception
	{
		internal ParityMismatchException(string message) : base(message)
		{
		}
	}

	/// <summary>
	/// The structural checks of verify-parity that read only the produced HC XML and the re-parsed grammar.xml (no
	/// LibLCM type), so they run on Linux in parser-tests. HCLoader spreads a project over several strata (Morphology,
	/// Clitics, Surface; HCLoader.cs:240-246) and an enclitic's rule and stem copy live in Clitics, so rules, entries and
	/// templates are read from every stratum, not the first.
	/// </summary>
	internal static class ParityStructure
	{
		private static IEnumerable<XElement> Strata(XDocument hcDoc) => hcDoc.Root.Element("Language").Element("Strata").Elements("Stratum");

		private static List<XElement> AllRules(XDocument hcDoc) =>
			Strata(hcDoc).SelectMany(s => s.Element("MorphologicalRuleDefinitions")?.Elements("MorphologicalRule") ?? Enumerable.Empty<XElement>()).ToList();

		private static List<XElement> AllEntries(XDocument hcDoc) =>
			Strata(hcDoc).SelectMany(s => s.Element("LexicalEntries")?.Elements("LexicalEntry") ?? Enumerable.Empty<XElement>()).ToList();

		/// <summary>
		/// Expected InsertSegments is derived from each traced-back fixture subrule's own
		/// InsertShape, not hardcoded: HCLoader represents an affix's underlying shape with a
		/// literal "+" marking where it attaches (HCLoader.cs:2712) -- a PREFIX's shape round-trips
		/// with the marker trailing (fixture "x" -> "x+", confirmed empirically via a live
		/// author+project run). No suffix fixture has been round-tripped yet (see README's coverage
		/// table), so a leading marker ("+x") is this command's best-understood but UNCONFIRMED
		/// mirror of that same convention for a suffix: when a suffix subrule is checked,
		/// <c>report["insertConventionConfirmed"]</c> is set false and a console line names the
		/// gap, rather than a match reporting success indistinguishable from the confirmed prefix case.
		/// </summary>
		internal static void CheckMorphologicalRules(XDocument hcDoc, GrammarModel grammar, IDictionary<string, object> report)
		{
			var rules = AllRules(hcDoc);
			var expectedCount = grammar.MorphologicalRules.Count;
			if (rules.Count != expectedCount)
				throw new ParityMismatchException($"expected {expectedCount} MorphologicalRule elements, found {rules.Count}");

			var insertConventionConfirmed = true;
			var claimed = new HashSet<string>();
			foreach (var rule in rules)
			{
				var ruleIdAttr = (string)rule.Attribute("id");
				var gloss = (string)rule.Element("Gloss");
				// author writes Gloss ?? MorphemeId ?? id (GrammarAuthor.cs), so that is the key; rules may share one gloss, and HCLoader gives no
				// other identity back, so a produced rule claims the first unclaimed fixture rule with that gloss whose subrules it matches.
				var candidates = gloss == null ? new List<MorphologicalRuleModel>()
					: grammar.MorphologicalRules.Values.Where(r => EffectiveGloss(r) == gloss && !claimed.Contains(r.Id)).ToList();
				if (candidates.Count == 0)
					throw new ParityMismatchException($"MorphologicalRule id=\"{ruleIdAttr}\": Gloss \"{gloss}\" does not trace back to an unclaimed fixture rule (author writes Gloss, else MorphemeId, else the rule id)");
				string firstFailure = null;
				MorphologicalRuleModel matched = null;
				foreach (var candidate in candidates)
				{
					var failure = SubruleMismatch(rule, ruleIdAttr, candidate);
					if (failure == null)
					{
						matched = candidate;
						break;
					}
					firstFailure = firstFailure ?? failure;
				}
				if (matched == null)
					throw new ParityMismatchException(firstFailure);
				claimed.Add(matched.Id);
				if (matched.Subrules.Any(sr => !sr.IsPrefix) && insertConventionConfirmed)
				{
					insertConventionConfirmed = false;
					Console.WriteLine("verify-parity: suffix InsertSegments convention (\"+\" + shape) is UNCONFIRMED -- no suffix fixture has been round-tripped against a live author+project run yet (see README).");
				}
			}
			report["morphologicalRuleCount"] = rules.Count;
			report["insertConventionConfirmed"] = insertConventionConfirmed;
		}

		/// <summary>The Gloss author wrote for a rule: the fixture's own Gloss, else its MorphemeId, else its id (GrammarAuthor.cs).</summary>
		internal static string EffectiveGloss(MorphologicalRuleModel rule) => rule.Gloss ?? rule.MorphemeId ?? rule.Id;

		private static string SubruleMismatch(XElement rule, string ruleIdAttr, MorphologicalRuleModel fixtureRule)
		{
			var producedSubrules = rule.Element("MorphologicalSubrules").Elements("MorphologicalSubrule").ToList();
			if (producedSubrules.Count != fixtureRule.Subrules.Count)
				return $"MorphologicalRule id=\"{ruleIdAttr}\" (fixture \"{fixtureRule.Id}\"): expected {fixtureRule.Subrules.Count} subrule(s), found {producedSubrules.Count}";
			for (var i = 0; i < producedSubrules.Count; i++)
			{
				var fixtureSubrule = fixtureRule.Subrules[i];
				var expectedInsert = fixtureSubrule.IsPrefix ? fixtureSubrule.InsertShape + "+" : "+" + fixtureSubrule.InsertShape;
				var insertShape = (string)producedSubrules[i].Element("MorphologicalOutput").Element("InsertSegments")?.Element("PhoneticShape");
				if (Nfc(insertShape) != Nfc(expectedInsert))
					return $"MorphologicalRule id=\"{ruleIdAttr}\" (fixture \"{fixtureRule.Id}\") subrule {i}: expected InsertSegments \"{expectedInsert}\" (fixture shape \"{fixtureSubrule.InsertShape}\" plus the morph-boundary marker), found \"{insertShape}\"";
			}
			return null;
		}

		/// <summary>
		/// The strata HCLoader produced are the three it always builds, in its order, on the one character table, with nothing in Surface: author never
		/// writes the ParserParameters HC/Strata string, so HCLoader.cs:240-246 is the whole layout (a grammar needing any other layout is refused when
		/// parsed). Phonological rules apply on Morphology (NotOnClitics defaults true, HCLoader.cs:112), so Clitics lists none and Morphology lists all.
		/// </summary>
		internal static void CheckStrata(XDocument hcDoc, GrammarModel grammar, IDictionary<string, object> report)
		{
			var strata = Strata(hcDoc).ToList();
			var names = strata.Select(st => (string)st.Element("Name")).ToList();
			var expectedNames = new[] { "Morphology", "Clitics", "Surface" };
			if (!names.SequenceEqual(expectedNames))
				throw new ParityMismatchException($"expected strata [{string.Join(",", expectedNames)}] in that order (HCLoader.cs:240-246), found [{string.Join(",", names)}]");
			var tables = strata.Select(st => (string)st.Attribute("characterDefinitionTable")).Distinct().ToList();
			if (tables.Count != 1)
				throw new ParityMismatchException($"strata use {tables.Count} character definition tables ({string.Join(",", tables)}), HCLoader gives all of them one");
			foreach (var name in new[] { "Morphology", "Clitics" })
			{
				var order = (string)strata[names.IndexOf(name)].Attribute("morphologicalRuleOrder");
				if (order != "unordered")
					throw new ParityMismatchException($"stratum \"{name}\" has morphologicalRuleOrder \"{order ?? "(absent)"}\", HCLoader makes it unordered (HCLoader.cs:240-243)");
			}
			// Application order is the stratum list's order, and HCLoader fills it in rule order, so the list must be the definitions' own sequence.
			var listed = Ids(strata[0].Attribute("phonologicalRules"));
			var defined = (hcDoc.Root.Element("Language").Element("PhonologicalRuleDefinitions")?.Elements() ?? Enumerable.Empty<XElement>()).Select(e => (string)e.Attribute("id")).ToList();
			if (!listed.SequenceEqual(defined))
				throw new ParityMismatchException($"stratum \"Morphology\" lists phonological rules [{string.Join(",", listed)}], expected the definitions' order [{string.Join(",", defined)}] (the fixture's rule order, checked by name)");
			if (listed.Count != grammar.PhonologicalRules.Count)
				throw new ParityMismatchException($"stratum \"Morphology\" lists {listed.Count} phonological rule(s), the fixture has {grammar.PhonologicalRules.Count}");
			CheckSplit("MorphologicalRule", strata, grammar.MorphologicalRules.Values.Count(r => !r.IsClitic), grammar.MorphologicalRules.Values.Count(r => r.IsClitic), "MorphologicalRuleDefinitions");
			CheckSplit("LexicalEntry", strata, grammar.LexicalEntries.Count(e => !e.InCliticsStratum), grammar.LexicalEntries.Count(e => e.InCliticsStratum), "LexicalEntries");
			if (Ids(strata[1].Attribute("phonologicalRules")).Count > 0)
				throw new ParityMismatchException("stratum \"Clitics\" lists phonological rules, HCLoader puts them on Morphology unless NotOnClitics is false (HCLoader.cs:326)");
			var surface = strata[2];
			var held = new[] { "MorphologicalRuleDefinitions", "LexicalEntries", "AffixTemplates" }.FirstOrDefault(n => surface.Element(n)?.HasElements == true);
			if (held != null || Ids(surface.Attribute("phonologicalRules")).Count > 0 || Ids(surface.Attribute("morphologicalRules")).Count > 0)
				throw new ParityMismatchException($"stratum \"Surface\" is not empty ({held ?? "it lists rules"}), HCLoader's Surface stratum holds nothing (HCLoader.cs:246)");
			report["strata"] = names;
		}

		private static void CheckSplit(string kind, List<XElement> strata, int morphologyExpected, int cliticsExpected, string container)
		{
			int Count(XElement stratum) => stratum.Element(container)?.Elements().Count() ?? 0;
			if (Count(strata[0]) != morphologyExpected || Count(strata[1]) != cliticsExpected)
				throw new ParityMismatchException($"{kind} split: Morphology holds {Count(strata[0])} and Clitics {Count(strata[1])}, the fixture puts {morphologyExpected} and {cliticsExpected} there");
			if (Count(strata[2]) != 0)
				throw new ParityMismatchException($"{kind} split: Surface holds {Count(strata[2])}");
		}

		private static List<string> Ids(XAttribute attribute) =>
			((string)attribute ?? "").Split(new[] { ' ' }, StringSplitOptions.RemoveEmptyEntries).ToList();

		/// <summary>
		/// The phonological rules HCLoader produced are the fixture's, in the fixture's order (the stratum's phonologicalRules order, which author
		/// writes as PhonRulesOS order, HCLoader.cs:315), each as the same kind with the same name, application order and subrule count. Rule
		/// names are the only text a rule carries into HC XML (the writer numbers ids itself, XmlLanguageWriter.cs:440, 517), so a name is the key.
		/// </summary>
		internal static void CheckPhonologicalRules(XDocument hcDoc, GrammarModel grammar, IDictionary<string, object> report)
		{
			var produced = hcDoc.Root.Element("Language").Element("PhonologicalRuleDefinitions")?.Elements().ToList() ?? new List<XElement>();
			if (produced.Count != grammar.PhonologicalRules.Count)
				throw new ParityMismatchException($"expected {grammar.PhonologicalRules.Count} phonological rule(s), found {produced.Count}");
			var listed = new HashSet<string>(Strata(hcDoc).SelectMany(st => ((string)st.Attribute("phonologicalRules") ?? "").Split(new[] { ' ' }, StringSplitOptions.RemoveEmptyEntries)));
			for (var i = 0; i < produced.Count; i++)
			{
				var expected = grammar.PhonologicalRules[i];
				var actual = produced[i];
				var expectedKind = expected.IsMetathesis ? "MetathesisRule" : "PhonologicalRule";
				if (actual.Name.LocalName != expectedKind || Nfc((string)actual.Element("Name")) != Nfc(expected.Name))
					throw new ParityMismatchException($"phonological rule {i}: expected {expectedKind} \"{expected.Name}\" (fixture \"{expected.Id}\"), found {actual.Name.LocalName} \"{(string)actual.Element("Name")}\"");
				// The writer omits leftToRightIterative, the default (XmlLanguageWriter.cs:457).
				var order = (string)actual.Attribute("multipleApplicationOrder") ?? "leftToRightIterative";
				if (order != expected.MultipleApplicationOrder)
					throw new ParityMismatchException($"{expectedKind} \"{expected.Name}\" (fixture \"{expected.Id}\"): expected multipleApplicationOrder \"{expected.MultipleApplicationOrder}\", found \"{order}\"");
				if (!expected.IsMetathesis)
				{
					var subrules = actual.Element("PhonologicalSubrules")?.Elements("PhonologicalSubrule").Count() ?? 0;
					if (subrules != expected.Subrules.Count)
						throw new ParityMismatchException($"PhonologicalRule \"{expected.Name}\" (fixture \"{expected.Id}\"): expected {expected.Subrules.Count} subrule(s), found {subrules}");
				}
				if (!listed.Contains((string)actual.Attribute("id")))
					throw new ParityMismatchException($"{expectedKind} \"{expected.Name}\" (fixture \"{expected.Id}\") is not listed by any stratum, so HC never applies it");
			}
			report["phonologicalRuleCount"] = produced.Count;
		}

		/// <summary>
		/// Each phonological rule's body is the fixture's: per subrule the input, output, left and right environment with their anchors and
		/// boundaries, the parts of speech and MPR features it requires, and for a metathesis rule the structural description and switch
		/// positions, compared by what the ids stand for (<see cref="PhonologicalRuleWalker"/>), since the writer numbers ids itself. The first
		/// difference fails, naming the rule, subrule and part.
		/// </summary>
		internal static void CheckPhonologicalRuleBodies(XDocument fixtureDoc, XDocument hcDoc, IDictionary<string, object> report)
		{
			var difference = PhonologicalRuleWalker.FirstDifference(fixtureDoc, hcDoc);
			if (difference != null)
				throw new ParityMismatchException(difference);
			report["phonologicalRuleBodiesCompared"] = PhonologicalRuleWalker.Describe(hcDoc).Sum(r => r.Parts.Count);
		}

		/// <summary>
		/// LCM decomposes text when it reads a project and composes it when it writes one, so the shape HCLoader reads back from a reopened project can
		/// differ from the fixture's in normalization form alone; shapes are compared as the same string, not the same code points.
		/// </summary>
		internal static string Nfc(string text) => text?.Normalize(System.Text.NormalizationForm.FormC);

		internal static void CheckLexicalEntries(XDocument hcDoc, GrammarModel grammar, IDictionary<string, object> report)
		{
			var entries = AllEntries(hcDoc);
			if (entries.Count != grammar.LexicalEntries.Count)
				throw new ParityMismatchException($"expected {grammar.LexicalEntries.Count} LexicalEntry elements, found {entries.Count}");
			foreach (var expected in grammar.LexicalEntries)
			{
				// author makes the fixture's LAST allomorph the lexeme form and the earlier ones alternate forms, and HCLoader emits
				// AlternateForms before the LexemeForm (HCLoader.cs:276), so the produced allomorphs come out in the fixture's order.
				var expectedShapes = expected.Allomorphs.Select(a => a.Shape).ToList();
				var found = entries.Any(e => e.Element("Allomorphs").Elements("Allomorph").Select(a => Nfc((string)a.Element("PhoneticShape"))).SequenceEqual(expectedShapes.Select(Nfc)));
				if (!found)
					throw new ParityMismatchException($"no produced LexicalEntry has the expected allomorph shapes [{string.Join(",", expectedShapes.Select(x => "\"" + x + "\""))}] in order");
			}
			report["lexicalEntryCount"] = entries.Count;
		}

		/// <summary>
		/// Confirms the slot order HCLoader produces: <c>template.SuffixSlotsRS.Concat(template.PrefixSlotsRS.Reverse())</c>
		/// (HCLoader.cs:298), with PrefixSlotsRS authored in reverse declaration order (GrammarAuthor.CreateAffixTemplatesAndSlots). The
		/// produced Slots list is therefore the fixture's suffix slots in declaration order, then its prefix slots in declaration
		/// order (innermost first within each direction, the order HC applies when synthesising and peels from the end when
		/// analysing, AnalysisAffixTemplatesRule.cs:31). A fixture may interleave the two directions; only the order within a
		/// direction is meaningful, so the expectation is built per direction. Each produced rule's Gloss is the traceable
		/// identifier here because HCLoader never lets a fixture force a literal HC MorphemeId (see docs research on liblcm
		/// authoring) -- `author` sets Gloss = the fixture's own MorphemeId whenever grammar.xml gives no separate Gloss.
		/// </summary>
		internal static void CheckSlotOrder(XDocument hcDoc, GrammarModel grammar, IDictionary<string, object> report)
		{
			// One produced AffixTemplate per fixture template (HCLoader builds one per part of speech); each is
			// matched by the glosses of its rules, then its slots are compared with the declared order or its reverse.
			var rulesById = AllRules(hcDoc).ToDictionary(r => (string)r.Attribute("id"), r => (string)r.Element("Gloss"));
			var produced = Strata(hcDoc).SelectMany(s => s.Element("AffixTemplates")?.Elements("AffixTemplate") ?? Enumerable.Empty<XElement>()).ToList();
			if (produced.Count != grammar.AffixTemplates.Count)
				throw new ParityMismatchException($"expected {grammar.AffixTemplates.Count} AffixTemplate elements, found {produced.Count}");

			var producedSlots = produced.Select(t => t.Elements("Slot").Select(s =>
			{
				// HCLoader copies IMoInflAffixSlot.Optional straight onto the slot (HCLoader.cs:1773), so a required slot stays
				// optional="false"; the optionality is part of the key and is compared with the fixture's own.
				return SlotKey(((string)s.Attribute("morphologicalRules") ?? "").Split(new[] { ' ' }, StringSplitOptions.RemoveEmptyEntries).Select(id => rulesById[id]), (string)s.Attribute("optional") == "true");
			}).ToList()).ToList();

			var unmatched = new List<List<string>>(producedSlots);
			var orderings = new List<Dictionary<string, object>>();
			var slotCount = 0;
			foreach (var expectedTemplate in grammar.AffixTemplates)
			{
				string KeyOf(SlotModel slot) => SlotKey(slot.RuleIds.Select(id => EffectiveGloss(grammar.MorphologicalRules[id])), slot.Optional);
				var expected = expectedTemplate.Slots.Where(sl => !sl.IsPrefix).Select(KeyOf).Concat(expectedTemplate.Slots.Where(sl => sl.IsPrefix).Select(KeyOf)).ToList();
				var match = unmatched.FirstOrDefault(p => p.SequenceEqual(expected));
				if (match == null)
				{
					throw new ParityMismatchException(
						$"AffixTemplate \"{expectedTemplate.Name}\": no produced template has slot order [{string.Join(",", expected)}] (suffix slots in declaration order, then prefix slots in declaration order; HCLoader.cs:298); " +
						$"produced: {string.Join(" | ", unmatched.Select(p => "[" + string.Join(",", p) + "]"))}");
				}
				unmatched.Remove(match);
				slotCount += match.Count;
				orderings.Add(new Dictionary<string, object>
				{
					["template"] = expectedTemplate.Name,
					["slotOrder"] = match.ToList(),
					["slotOrderingRule"] = "suffix slots in declaration order, then prefix slots in declaration order (PrefixSlotsRS authored reversed, HCLoader.cs:298)",
				});
			}

			report["slotCount"] = slotCount;
			report["templateOrders"] = orderings;
		}

		/// <summary>A slot's rules and optionality as one comparable key: HCLoader gives a slot no rule order, so the glosses are sorted; a required slot ends "!required".</summary>
		private static string SlotKey(IEnumerable<string> glosses, bool optional) =>
			string.Join("+", glosses.OrderBy(g => g, StringComparer.Ordinal)) + (optional ? "" : "!required");

		/// <summary>What the lexicon export writes per LexEntry depends on these facts about the authored entry.</summary>
		internal sealed class LexEntryShape
		{
			/// <summary>MorphoSyntaxAnalysesOC.Count.</summary>
			internal int MsaCount { get; set; }
			/// <summary>The lexeme form's morph type is circumfix.</summary>
			internal bool IsCircumfix { get; set; }
			/// <summary>Morph types among the lexeme form and alternate forms (the halves of a circumfix).</summary>
			internal bool HasPrefixForm { get; set; }
			internal bool HasSuffixForm { get; set; }
			internal bool HasInfixForm { get; set; }
			/// <summary>A form of the entry has the enclitic morph type.</summary>
			internal bool IsEnclitic { get; set; }
			/// <summary>For an entry with no MSA: the MSA counts of each component lexeme of each typed variant or complex-form reference.</summary>
			internal IReadOnlyList<int> TypedReferenceComponentMsaCounts { get; set; } = new int[0];
		}

		/// <summary>
		/// How many \lx records XAMPLE's lex.txt holds, derived as Src/Transforms/Application/FxtM3ParserToXAmpleLex.xsl
		/// writes them from the authored LexEntries, not from grammar.xml (env and msa copies are allomorphs and MSAs of one
		/// entry, so they are not extra records):
		/// one record per (LexEntry, MSA) (:116);
		/// a circumfix MSA adds one for its suffix half (:261, MoInflAffMsa) and one for an infix half written after a prefix half (:241);
		/// an enclitic MSA adds a second record, the enclitic written as a root (:587-610, CliticAsRoot with bOutputLxField=Y, :1004);
		/// an entry with no MSA writes one record per MSA of each component lexeme of a reference that carries a variant or
		/// complex-form type (:139, :189; an untyped reference writes none).
		/// </summary>
		internal static int ExpectedXampleLexRecords(IEnumerable<LexEntryShape> entries)
		{
			var total = 0;
			foreach (var entry in entries)
			{
				if (entry.MsaCount == 0)
				{
					total += entry.TypedReferenceComponentMsaCounts.Sum();
					continue;
				}
				var perMsa = 1;
				if (entry.IsCircumfix)
				{
					if (entry.HasSuffixForm)
						perMsa++;
					if (entry.HasInfixForm && entry.HasPrefixForm)
						perMsa++;
				}
				if (entry.IsEnclitic)
					perMsa++;
				total += entry.MsaCount * perMsa;
			}
			return total;
		}
	}
}