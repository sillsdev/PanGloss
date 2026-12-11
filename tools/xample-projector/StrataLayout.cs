using System;
using System.Collections.Generic;
using System.Linq;
using System.Xml.Linq;

namespace XampleProjector
{
	/// <summary>
	/// How a fixture with several strata is laid out in a FieldWorks project, and how the projection is checked against it. FieldWorks has no stratum
	/// object: HCLoader always builds Morphology, Clitics and Surface (HCLoader.cs:240-246), and the ParserParameters HC/Strata string moves
	/// rules, stem entries, templates and phonological rules out of them into new strata, each named by its first member, by comparing the
	/// FieldWorks name: <c>ShortName</c> for a stem entry and an affix rule (<c>LoadLexEntries</c>, <c>LoadAffixProcessRule</c>), the <c>Name</c> text for a
	/// phonological rule and an affix template (<c>LoadPhonologicalRule</c>, <c>LoadAffixTemplate</c>); see <c>CreateStrata</c> and <c>MoveRule</c>.
	/// Every move is by name and takes every item of that name from both Morphology and Clitics, so a fixture is expressible only when its stratum
	/// membership is a function of those names. This type decides that, writes the string, and states what the projected strata must hold.
	/// It touches no LibLCM type: the names are handed in, read from the authored project.
	/// </summary>
	internal static class StrataLayout
	{
		/// <summary>The words HCLoader reads in a stratum group as a stratum to merge into rather than a rule to move (CreateStrata).</summary>
		private static readonly string[] ReservedTokens = { "Clitics", "CompoundRules", "Morphology", "Phonology", "Templates" };

		/// <summary>True when the fixture has more than one stratum besides Clitics, which only the HC/Strata string can express.</summary>
		internal static bool IsLayered(GrammarModel grammar) => grammar.Strata.Count > 1;

		/// <summary>
		/// The named refusal for a layered fixture. Every item the HC/Strata string moves ends with no Stratum: HCLoader's <c>MoveMatchingItems</c>
		/// (HCLoader.cs:509-521) adds the item to the new stratum, then removes it from the old one, and Machine's <c>Stratum</c> collection handlers
		/// (Stratum.cs, EntriesChanged / MorphologicalRulesChanged / TemplatesChanged) set <c>Stratum = null</c> on the removal that follows the
		/// <c>Stratum = this</c> of the add. <c>XmlLanguageWriter</c> (entry.Stratum.CharacterDefinitionTable, rule.Stratum.CharacterDefinitionTable) and
		/// <c>SynthesisStratumRule</c> (RootAllomorph.Morpheme.Stratum.Depth) then dereference null. It is the loader, not the layout: any multi-stratum
		/// HC/Strata string that moves a stem entry or an affix rule does it. Run-verified by the conformance lead (FieldWorks 9.3.11 HCLoader with
		/// Machine 3.8.2 and 3.9.6; _briefs/conformance/hcloader-strata-defect.md): a moved entry throws NullReferenceException in Morpher.Synthesize
		/// and in XmlLanguageWriter.Save; a moved rule throws in the writer only (an in-memory parse of the rule alone gives the fixed loader's counts);
		/// the loader reports no diagnostic. Templates share the code path and were not run. Remove this refusal when FieldWorks removes before it
		/// adds (the fix checked), then the rest of this file, WriteStrata and the strata probes apply as written.
		/// </summary>
		internal static void RefuseUntilHcLoaderKeepsStratum(GrammarModel grammar)
		{
			if (!IsLayered(grammar))
				return;
			throw new GrammarAuthorException(
				$"Strata: the fixture has {grammar.Strata.Count} strata besides Clitics ({string.Join(", ", grammar.Strata.Select(st => st.Name))}) " +
				"(unsupported -- only the ParserParameters HC/Strata string can lay them out, and HCLoader.MoveMatchingItems (HCLoader.cs:509-521) adds each moved item to its new stratum and then removes it from the old one; " +
				"the Stratum collection handlers set item.Stratum = null on that removal, so every moved entry and rule (and, by the same code path, template) has no Stratum and XmlLanguageWriter and the synthesis rule dereference null; a FieldWorks defect confirmed by running HCLoader, see _briefs/conformance/hcloader-strata-defect.md; not something author can lay out around)");
		}

		private sealed class Item
		{
			internal string Kind;
			internal string Id;
			internal string Name;
			/// <summary>Index into <see cref="GrammarModel.Strata"/>, or -1 for Clitics.</summary>
			internal int Stratum;
		}

		private static string StratumLabel(GrammarModel grammar, int index) => index < 0 ? "Clitics" : "\"" + grammar.Strata[index].Name + "\"";

		/// <summary>
		/// The strata groups HC/Strata needs, one list of names per non-empty fixture stratum, in order. <paramref name="entryNames"/> maps every
		/// LexicalEntry id (Clitics ones too) and <paramref name="ruleNames"/> every derivational and clitic MorphologicalRule id to the name
		/// FieldWorks gives the authored item, <paramref name="phonologicalNames"/> every phonological rule id and <paramref name="templateNames"/> every
		/// fixture template name to the name read back from the project (LibLCM may store text in another normalization form). Refuses by name any item whose name would move it, or something else, into the wrong stratum.
		/// </summary>
		internal static IReadOnlyList<IReadOnlyList<string>> Plan(GrammarModel grammar, IReadOnlyDictionary<string, string> entryNames, IReadOnlyDictionary<string, string> ruleNames,
			IReadOnlyDictionary<string, string> phonologicalNames, IReadOnlyDictionary<string, string> templateNames)
		{
			var items = new List<Item>();
			for (var i = 0; i < grammar.Strata.Count; i++)
			{
				var stratum = grammar.Strata[i];
				foreach (var id in stratum.PhonologicalRuleIds)
					items.Add(new Item { Kind = "phonological rule", Id = id, Name = phonologicalNames[id], Stratum = i });
				foreach (var id in stratum.EntryIds)
					items.Add(new Item { Kind = "lexical entry", Id = id, Name = entryNames[id], Stratum = i });
				foreach (var id in stratum.DerivationalRuleIds)
					items.Add(new Item { Kind = "morphological rule", Id = id, Name = ruleNames[id], Stratum = i });
				foreach (var name in stratum.TemplateNames)
					items.Add(new Item { Kind = "affix template", Id = name, Name = templateNames[name], Stratum = i });
			}
			foreach (var entry in grammar.LexicalEntries.Where(e => e.InCliticsStratum))
				items.Add(new Item { Kind = "lexical entry", Id = entry.Id, Name = entryNames[entry.Id], Stratum = -1 });
			foreach (var rule in grammar.MorphologicalRules.Values.Where(r => r.IsClitic))
				items.Add(new Item { Kind = "morphological rule", Id = rule.Id, Name = ruleNames[rule.Id], Stratum = -1 });

			foreach (var item in items.Where(it => it.Stratum >= 0))
			{
				var label = $"{item.Kind} \"{item.Id}\" in stratum {StratumLabel(grammar, item.Stratum)}";
				if (string.IsNullOrWhiteSpace(item.Name) || item.Name != item.Name.Trim())
					throw new GrammarAuthorException($"Strata: {label} has the FieldWorks name \"{item.Name}\", which the HC/Strata string cannot carry (unsupported -- the string is split on commas and parentheses and each name is trimmed, ParseStrataString)");
				if (item.Name.IndexOfAny(new[] { ',', '(', ')' }) >= 0)
					throw new GrammarAuthorException($"Strata: {label} has the FieldWorks name \"{item.Name}\", which contains a comma or parenthesis (unsupported -- the HC/Strata string is split on them, ParseStrataString)");
				if (ReservedTokens.Contains(item.Name))
					throw new GrammarAuthorException($"Strata: {label} has the FieldWorks name \"{item.Name}\", which HC/Strata reads as a built-in stratum (unsupported -- CreateStrata treats Clitics, CompoundRules, Morphology, Phonology and Templates as stratum names, not rule names)");
			}

			var groups = new List<IReadOnlyList<string>>();
			var used = new Dictionary<string, Item>();
			for (var i = 0; i < grammar.Strata.Count; i++)
			{
				var names = new List<string>();
				foreach (var item in items.Where(it => it.Stratum == i))
				{
					if (names.Contains(item.Name))
						continue;
					names.Add(item.Name);
					used[item.Name] = item;
				}
				if (names.Count > 0)
					groups.Add(names);
			}
			foreach (var name in used.Keys)
			{
				var holders = items.Where(it => it.Name == name).ToList();
				var other = holders.FirstOrDefault(it => it.Stratum != used[name].Stratum);
				if (other != null)
				{
					var first = used[name];
					throw new GrammarAuthorException(
						$"Strata: the {first.Kind} \"{first.Id}\" (stratum {StratumLabel(grammar, first.Stratum)}) and the {other.Kind} \"{other.Id}\" (stratum {StratumLabel(grammar, other.Stratum)}) both have the FieldWorks name \"{name}\" " +
						"(unsupported -- HC/Strata moves every item of a name together out of Morphology and Clitics (MoveRule), so two items of one name cannot sit in different strata)");
				}
			}
			return groups;
		}

		/// <summary>The HC/Strata text for the groups: each stratum a parenthesised list, comma separated (ParseStrataString).</summary>
		internal static string ToStrataString(IReadOnlyList<IReadOnlyList<string>> groups) =>
			string.Join(", ", groups.Select(g => "(" + string.Join(", ", g) + ")"));

		/// <summary>What one projected stratum must hold: the same members the fixture's stratum lists, compared by what survives into HC XML.</summary>
		private sealed class Expected
		{
			internal List<string> PhonologicalRuleNames = new List<string>();
			internal List<string> RuleGlosses = new List<string>();
			internal List<string> EntryShapes = new List<string>();
			internal List<string> TemplateNames = new List<string>();
			internal bool IsEmpty => PhonologicalRuleNames.Count + RuleGlosses.Count + EntryShapes.Count + TemplateNames.Count == 0;
		}

		private static string ShapesKey(IEnumerable<string> shapes) => string.Join("\u001f", shapes.Select(ParityStructure.Nfc));

		private static Expected ExpectedFor(GrammarModel grammar, StratumModel stratum)
		{
			var expected = new Expected();
			expected.PhonologicalRuleNames.AddRange(stratum.PhonologicalRuleIds.Select(id => ParityStructure.Nfc(grammar.PhonologicalRules.First(r => r.Id == id).Name)));
			var ruleIds = new List<string>(stratum.DerivationalRuleIds);
			foreach (var template in grammar.AffixTemplates.Where(t => stratum.TemplateNames.Contains(t.Name)))
				foreach (var id in template.Slots.SelectMany(sl => sl.RuleIds))
					if (!ruleIds.Contains(id))
						ruleIds.Add(id);
			expected.RuleGlosses.AddRange(ruleIds.Select(id => ParityStructure.EffectiveGloss(grammar.MorphologicalRules[id])));
			expected.EntryShapes.AddRange(stratum.EntryIds.Select(id => ShapesKey(grammar.LexicalEntries.First(e => e.Id == id).Allomorphs.Select(a => a.Shape))));
			expected.TemplateNames.AddRange(stratum.TemplateNames.Select(ParityStructure.Nfc));
			return expected;
		}

		/// <summary>
		/// Checks the strata HCLoader produced from the HC/Strata string against the fixture's: the non-empty fixture strata in order (empty ones are
		/// dropped by CreateStrata), then Clitics when the fixture has an enclitic, nothing else (no Morphology left over, no Surface, which is
		/// empty and dropped too); one table; every stratum unordered; and in each stratum the same phonological rules in order and the same
		/// rule glosses, entries and template names, as multisets.
		/// </summary>
		internal static void Check(XDocument hcDoc, GrammarModel grammar, IDictionary<string, object> report)
		{
			var language = hcDoc.Root.Element("Language");
			var strata = language.Element("Strata").Elements("Stratum").ToList();
			var expected = grammar.Strata.Select(st => ExpectedFor(grammar, st)).Where(e => !e.IsEmpty).ToList();
			var hasClitics = grammar.MorphologicalRules.Values.Any(r => r.IsClitic) || grammar.LexicalEntries.Any(e => e.InCliticsStratum);
			var names = strata.Select(st => (string)st.Element("Name")).ToList();
			if (strata.Count != expected.Count + (hasClitics ? 1 : 0))
				throw new ParityMismatchException($"expected {expected.Count} fixture stratum(s){(hasClitics ? " then Clitics" : "")} (CreateStrata drops empty strata), found {strata.Count} [{string.Join(",", names)}]");
			if (hasClitics && names[names.Count - 1] != "Clitics")
				throw new ParityMismatchException($"the last stratum must be Clitics (CreateStrata), found \"{names[names.Count - 1]}\"");
			if (strata.Select(st => (string)st.Attribute("characterDefinitionTable")).Distinct().Count() != 1)
				throw new ParityMismatchException("strata use more than one character definition table, HCLoader gives all of them one");
			foreach (var st in strata)
			{
				if ((string)st.Attribute("morphologicalRuleOrder") != "unordered")
					throw new ParityMismatchException($"stratum \"{(string)st.Element("Name")}\" has morphologicalRuleOrder \"{(string)st.Attribute("morphologicalRuleOrder") ?? "(absent)"}\", HCLoader makes every stratum unordered (CreateStrata)");
			}

			var phonologicalNames = (language.Element("PhonologicalRuleDefinitions")?.Elements() ?? Enumerable.Empty<XElement>())
				.ToDictionary(e => (string)e.Attribute("id"), e => ParityStructure.Nfc((string)e.Element("Name")));
			for (var i = 0; i < expected.Count; i++)
			{
				var produced = strata[i];
				var label = $"stratum {i + 1} (\"{names[i]}\")";
				var phon = ((string)produced.Attribute("phonologicalRules") ?? "").Split(new[] { ' ' }, StringSplitOptions.RemoveEmptyEntries)
					.Select(id => phonologicalNames.TryGetValue(id, out var name) ? name : "?" + id).ToList();
				if (!phon.SequenceEqual(expected[i].PhonologicalRuleNames))
					throw new ParityMismatchException($"{label} lists phonological rules [{string.Join(",", phon)}], the fixture's stratum has [{string.Join(",", expected[i].PhonologicalRuleNames)}] in that order");
				var rules = (produced.Element("MorphologicalRuleDefinitions")?.Elements("MorphologicalRule") ?? Enumerable.Empty<XElement>()).Select(r => (string)r.Element("Gloss") ?? "").ToList();
				SameMembers(label, "morphological rule Gloss", rules, expected[i].RuleGlosses);
				var entries = (produced.Element("LexicalEntries")?.Elements("LexicalEntry") ?? Enumerable.Empty<XElement>())
					.Select(e => ShapesKey(e.Element("Allomorphs").Elements("Allomorph").Select(a => (string)a.Element("PhoneticShape")))).ToList();
				SameMembers(label, "lexical entry shapes", entries.Select(e => e.Replace('\u001f', '|')).ToList(), expected[i].EntryShapes.Select(e => e.Replace('\u001f', '|')).ToList());
				var templates = (produced.Element("AffixTemplates")?.Elements("AffixTemplate") ?? Enumerable.Empty<XElement>()).Select(t => ParityStructure.Nfc((string)t.Element("Name"))).ToList();
				SameMembers(label, "affix template name", templates, expected[i].TemplateNames, distinct: true);
			}
			if (hasClitics)
			{
				var clitics = strata[strata.Count - 1];
				int Count(string container) => clitics.Element(container)?.Elements().Count() ?? 0;
				var cliticRules = grammar.MorphologicalRules.Values.Count(r => r.IsClitic);
				var cliticEntries = grammar.LexicalEntries.Count(e => e.InCliticsStratum);
				if (Count("MorphologicalRuleDefinitions") != cliticRules || Count("LexicalEntries") != cliticEntries)
					throw new ParityMismatchException($"Clitics holds {Count("MorphologicalRuleDefinitions")} rule(s) and {Count("LexicalEntries")} entr(ies), the fixture puts {cliticRules} and {cliticEntries} there");
				if (((string)clitics.Attribute("phonologicalRules") ?? "").Length > 0)
					throw new ParityMismatchException("stratum \"Clitics\" lists phonological rules, HCLoader puts them on the last custom stratum or Morphology (NotOnClitics, CreateStrata)");
			}
			report["strata"] = names;
			report["stratumCount"] = strata.Count;
		}

		private static void SameMembers(string label, string what, List<string> produced, List<string> expected, bool distinct = false)
		{
			// A template is built once per part of speech, so the same template name can come back more than once.
			var left = (distinct ? produced.Distinct() : produced).OrderBy(x => x, StringComparer.Ordinal).ToList();
			var right = expected.OrderBy(x => x, StringComparer.Ordinal).ToList();
			if (!left.SequenceEqual(right))
				throw new ParityMismatchException($"{label}: {what} differ: produced [{string.Join(",", left)}], the fixture's stratum has [{string.Join(",", right)}]");
		}
	}
}
