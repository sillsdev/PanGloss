using System.Collections.Generic;
using System.Linq;

namespace XampleProjector
{
	internal static class EncliticPairing
	{
		/// <summary>
		/// Pairs each clitic rule with its stem entry copy. HCLoader emits one FieldWorks enclitic entry as a clitic rule
		/// (LoadMorphologicalRules into the Clitics stratum, HCLoader.cs:305) plus a stem copy (LoadLexEntries into the same
		/// stratum, HCLoader.cs:301), both built from that entry's one allomorph, so the pair share the allomorph's shape.
		/// A rule is paired when exactly one unpaired Clitics-stratum entry has a part of speech and one allomorph of
		/// that shape, and no other unpaired rule shares the shape; two rules or two entries with one shape cannot be
		/// told apart (a prohibition names ids), so such a rule is refused naming it, and --enclitic-of pairs it.
		/// Explicit pairs are kept as given.
		/// </summary>
		internal static Dictionary<string, string> DeriveEncliticPairs(GrammarModel grammar, IReadOnlyDictionary<string, string> explicitPairs)
		{
			var pairs = new Dictionary<string, string>();
			foreach (var kv in explicitPairs)
				pairs[kv.Key] = kv.Value;
			var pairedRules = new HashSet<string>(pairs.Values);
			var unpairedRules = grammar.MorphologicalRules.Values.Where(r => r.IsClitic && !pairedRules.Contains(r.Id)).ToList();
			var candidates = grammar.LexicalEntries
				.Where(e => e.InCliticsStratum && !pairs.ContainsKey(e.Id) && e.PartOfSpeechId != null && e.Allomorphs.Count == 1)
				.ToList();
			foreach (var rule in unpairedRules)
			{
				var shape = rule.Subrules[0].InsertShape;
				var entries = candidates.Where(e => e.Allomorphs[0].Shape == shape).ToList();
				var rivals = unpairedRules.Where(r => r.Id != rule.Id && r.Subrules[0].InsertShape == shape).ToList();
				if (entries.Count == 0)
					throw new GrammarAuthorException($"author.enclitic: clitic rule \"{rule.Id}\" has no stem entry copy in the Stratum named Clitics with one allomorph of its shape \"{shape}\" and a part of speech (pass --enclitic-of entryId={rule.Id} if the copy differs). HCLoader can emit a clitic rule with no stem copy, from an enclitic-typed MoAffixAllomorph on an entry with a stem MSA (a MoStemAllomorph form gives both); author does not author that shape yet");
				if (entries.Count > 1 || rivals.Count > 0)
					throw new GrammarAuthorException($"author.enclitic: clitic rule \"{rule.Id}\" cannot be paired by shape \"{shape}\" ({entries.Count} candidate entries [{string.Join(",", entries.Select(e => e.Id))}], {rivals.Count} other rule(s) of that shape); pass --enclitic-of entryId={rule.Id}");
				pairs[entries[0].Id] = rule.Id;
			}
			return pairs;
		}
	}
}
