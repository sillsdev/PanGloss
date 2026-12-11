using System;
using System.Collections.Generic;
using System.Linq;
using System.Xml.Linq;

namespace XampleProjector
{
	/// <summary>
	/// The verify-parity check for rules that sit in no template slot. HCLoader emits them from a derivational affix (<c>MoDerivAffMsa</c>,
	/// HCLoader.cs:932-933) and lists them in the Morphology stratum's own rule list (<c>AddMorphologicalRule</c>, HCLoader.cs:965-973; a slotted
	/// rule is added to no stratum, HCLoader.cs:938-939), with the From part of speech as the required one and the To part of speech as the output
	/// (HCLoader.cs:975-990), not partial. It reads only the produced HC XML and the re-parsed grammar.xml, so it runs on Linux in parser-tests.
	/// </summary>
	internal static class DerivationalRules
	{
		/// <summary>The From and To parts of speech to author for a rule; either is null when absent (a derivational affix may have neither, an inflectional one needs a required part of speech).</summary>
		internal static (T From, T To) PartsOfSpeech<T>(MorphologicalRuleModel rule, IReadOnlyDictionary<string, T> posMap) where T : class =>
			(rule.RequiredPartOfSpeechId == null && rule.IsDerivational ? null : posMap[rule.RequiredPartOfSpeechId],
				rule.IsDerivational && rule.OutputPartOfSpeechId != null ? posMap[rule.OutputPartOfSpeechId] : null);

		/// <summary>Refuses an --msa-copies group holding a rule that sits in no template slot.</summary>
		internal static void RefuseCopies(IEnumerable<MorphologicalRuleModel> groupRules)
		{
			var derivational = groupRules.FirstOrDefault(r => r.IsDerivational);
			if (derivational != null)
				throw new GrammarAuthorException($"author.msa-copies: rule \"{derivational.Id}\" is not in a template slot (an MSA copy of a derivational affix is unsupported)");
		}
	}

	internal static class DerivationalRuleParity
	{
		internal static void Check(XDocument hcDoc, GrammarModel grammar, IDictionary<string, object> report)
		{
			var language = hcDoc.Root.Element("Language");
			// HCLoader's own layout lists the derivational rules on Morphology; the HC/Strata layout spreads them over the fixture's strata, so every
			// stratum but Clitics (whose list holds the enclitic rules) is read. StrataLayout checks which stratum holds which, by rule Gloss as a multiset only (two rules of one Gloss swapped between strata would pass).
			var allStrata = language.Element("Strata").Elements("Stratum").ToList();
			var readStrata = StrataLayout.IsLayered(grammar) ? allStrata.Where(st => (string)st.Element("Name") != "Clitics").ToList() : allStrata.Take(1).ToList();
			var produced = readStrata.SelectMany(st => st.Element("MorphologicalRuleDefinitions")?.Elements("MorphologicalRule") ?? Enumerable.Empty<XElement>())
				.ToDictionary(r => (string)r.Attribute("id"));
			var listed = readStrata.SelectMany(st => ((string)st.Attribute("morphologicalRules") ?? "").Split(new[] { ' ' }, StringSplitOptions.RemoveEmptyEntries)).ToList();

			var expected = grammar.MorphologicalRules.Values.Where(r => r.IsDerivational).ToList();
			if (listed.Count != expected.Count)
				throw new ParityMismatchException($"stratum \"Morphology\" lists {listed.Count} morphological rule(s), the fixture has {expected.Count} rule(s) in no template slot (derivational affixes, HCLoader.cs:965-973)");

			var slotted = new HashSet<string>(language.Element("Strata").Elements("Stratum")
				.SelectMany(s => s.Element("AffixTemplates")?.Elements("AffixTemplate") ?? Enumerable.Empty<XElement>())
				.SelectMany(t => t.Elements("Slot"))
				.SelectMany(s => ((string)s.Attribute("morphologicalRules") ?? "").Split(new[] { ' ' }, StringSplitOptions.RemoveEmptyEntries)));
			var partOfSpeechNames = language.Element("PartsOfSpeech")?.Elements("PartOfSpeech")
				.ToDictionary(p => (string)p.Attribute("id"), p => ParityStructure.Nfc((string)p.Element("Name"))) ?? new Dictionary<string, string>();
			var posNames = grammar.PartsOfSpeech.ToDictionary(p => p.Id, p => ParityStructure.Nfc(p.Name));

			var claimed = new HashSet<string>();
			var producedOrder = new List<string>();
			foreach (var id in listed)
			{
				if (!produced.TryGetValue(id, out var rule))
					throw new ParityMismatchException($"stratum \"Morphology\" lists rule \"{id}\", which is not one of its MorphologicalRule definitions");
				if (slotted.Contains(id))
					throw new ParityMismatchException($"MorphologicalRule id=\"{id}\" is both listed by stratum \"Morphology\" and named by a template slot (HCLoader gives a slotted rule to no stratum, HCLoader.cs:938-939)");
				var gloss = (string)rule.Element("Gloss");
				var match = expected.FirstOrDefault(r => !claimed.Contains(r.Id) && ParityStructure.EffectiveGloss(r) == gloss && ContentMismatch(rule, r, partOfSpeechNames, posNames) == null);
				if (match == null)
				{
					var sameGloss = expected.FirstOrDefault(r => !claimed.Contains(r.Id) && ParityStructure.EffectiveGloss(r) == gloss);
					throw new ParityMismatchException(sameGloss == null
						? $"MorphologicalRule id=\"{id}\" listed by stratum \"Morphology\": Gloss \"{gloss}\" does not trace back to an unclaimed fixture rule in no template slot"
						: ContentMismatch(rule, sameGloss, partOfSpeechNames, posNames));
				}
				claimed.Add(match.Id);
				producedOrder.Add(match.Id);
			}

			var fixtureOrder = expected.Select(r => r.Id).ToList();
			var orderMatches = producedOrder.SequenceEqual(fixtureOrder);
			if (!orderMatches)
				Console.WriteLine($"verify-parity: stratum \"Morphology\" lists its unslotted rules as [{string.Join(",", producedOrder)}], the fixture defines them as [{string.Join(",", fixtureOrder)}]; the stratum is unordered (HCLoader.cs:240), so this cannot change a parse");
			report["unslottedRuleCount"] = listed.Count;
			report["unslottedRuleOrder"] = producedOrder;
			report["unslottedRuleOrderMatchesFixture"] = orderMatches;
		}

		/// <summary>Null when the produced rule is the fixture rule's required and output parts of speech and is not partial.</summary>
		private static string ContentMismatch(XElement rule, MorphologicalRuleModel fixtureRule, Dictionary<string, string> producedNames, Dictionary<string, string> fixtureNames)
		{
			var id = (string)rule.Attribute("id");
			var label = $"MorphologicalRule id=\"{id}\" (fixture \"{fixtureRule.Id}\")";
			if ((string)rule.Attribute("partial") == "true")
				return $"{label}: is partial, a derivational affix is not (HCLoader.cs:975-1023 sets no IsPartial)";
			string Names(string attribute) => string.Join(",", ((string)rule.Attribute(attribute) ?? "").Split(new[] { ' ' }, StringSplitOptions.RemoveEmptyEntries)
				.Select(p => producedNames.TryGetValue(p, out var name) ? name : "?" + p).OrderBy(n => n, StringComparer.Ordinal));
			string Expected(string posId) => posId == null ? "" : fixtureNames[posId];
			var required = Names("requiredPartsOfSpeech");
			if (required != Expected(fixtureRule.RequiredPartOfSpeechId))
				return $"{label}: expected requiredPartsOfSpeech \"{Expected(fixtureRule.RequiredPartOfSpeechId)}\" (the From part of speech), found \"{required}\"";
			var output = Names("outputPartOfSpeech");
			if (output != Expected(fixtureRule.OutputPartOfSpeechId))
				return $"{label}: expected outputPartOfSpeech \"{Expected(fixtureRule.OutputPartOfSpeechId)}\" (the To part of speech), found \"{output}\"";
			return null;
		}
	}
}
