using System;
using System.Collections.Generic;
using System.Linq;

namespace XampleProjector
{
	/// <summary>
	/// Refuses grammars whose HC XML carries unambiguous evidence of variants, MSA copies, or
	/// environment copies when the matching author flag (--variant-of, --msa-copies, --env-copies)
	/// is omitted, so author never silently drops a LexEntryRef or splits one FieldWorks entry/allomorph
	/// across separate records.
	/// </summary>
	internal static class CopyFlagGuards
	{
		internal static void RefuseMissingFlags(
			GrammarModel grammar,
			IReadOnlyList<IReadOnlyList<string>> msaCopyGroups,
			IReadOnlyDictionary<string, string> variantOf,
			IReadOnlyList<IReadOnlyList<string>> envCopyGroups)
		{
			CheckMissingVariantOf(grammar, variantOf);
			CheckMissingMsaCopies(grammar, msaCopyGroups, variantOf);
			CheckMissingEnvCopies(grammar, envCopyGroups);
		}

		// HCLoader emits a variant under its main entry's MSA, so both carry the same MorphemeId and POS.
		private static void CheckMissingVariantOf(GrammarModel grammar, IReadOnlyDictionary<string, string> variantOf)
		{
			var groups = grammar.LexicalEntries
				.Where(e => !e.InCliticsStratum && !string.IsNullOrEmpty(e.MorphemeId))
				.GroupBy(e => (e.MorphemeId, e.PartOfSpeechId))
				.Where(g => g.Count() > 1);

			foreach (var group in groups)
			{
				var groupIds = new HashSet<string>(group.Select(e => e.Id), StringComparer.Ordinal);
				var roots = group
					.Where(e => !(variantOf.TryGetValue(e.Id, out var mainId) && groupIds.Contains(mainId)))
					.ToList();
				if (roots.Count <= 1)
					continue;
				var posLabel = group.Key.PartOfSpeechId ?? "(none)";
				throw new GrammarAuthorException(
					$"author.variant-of: entries [{string.Join(", ", roots.Select(e => e.Id))}] share MorphemeId \"{group.Key.MorphemeId}\" and partOfSpeech \"{posLabel}\" " +
					$"(HCLoader emits a variant entry under its main entry's MSA); pass --variant-of {roots[1].Id}={roots[0].Id}");
			}
		}

		// HCLoader copies every ad hoc prohibition onto every MSA copy of an entry or affix.
		private static void CheckMissingMsaCopies(
			GrammarModel grammar,
			IReadOnlyList<IReadOnlyList<string>> msaCopyGroups,
			IReadOnlyDictionary<string, string> variantOf)
		{
			var msaGroupOf = BuildGroupMap(msaCopyGroups);
			var alloSigs = BuildBindingSignatures(grammar.AllomorphCoOccurrenceRules);
			var morphSigs = BuildBindingSignatures(grammar.MorphemeCoOccurrenceRules);

			var entryIndex = BuildEntryIndex(grammar.LexicalEntries);
			CheckAffixMsaCopies(grammar, msaGroupOf, alloSigs, morphSigs);
			CheckStemMsaCopies(grammar, msaGroupOf, variantOf, alloSigs, morphSigs, entryIndex);
			CheckVariantMainMsaCopies(grammar, msaGroupOf, variantOf, entryIndex);
		}

		private static void CheckAffixMsaCopies(
			GrammarModel grammar,
			IReadOnlyDictionary<string, int> msaGroupOf,
			IReadOnlyDictionary<string, string> alloSigs,
			IReadOnlyDictionary<string, string> morphSigs)
		{
			var slotsByRule = new Dictionary<string, List<string>>(StringComparer.Ordinal);
			foreach (var template in grammar.AffixTemplates)
			{
				foreach (var slot in template.Slots)
				{
					foreach (var rid in slot.RuleIds)
					{
						if (!slotsByRule.TryGetValue(rid, out var list))
						{
							list = new List<string>();
							slotsByRule[rid] = list;
						}
						list.Add(slot.Name);
					}
				}
			}

			var groups = grammar.MorphologicalRules.Values
				.Where(r => !r.IsClitic && !r.IsDerivational && r.Subrules.Count > 0 && !r.Subrules[0].IsCircumfix
					&& slotsByRule.ContainsKey(r.Id)
					&& (morphSigs.ContainsKey(r.Id) || r.Subrules.All(s => alloSigs.ContainsKey(s.Id))))
				.GroupBy(r =>
				{
					var slotKey = string.Join(",", slotsByRule[r.Id].OrderBy(x => x, StringComparer.Ordinal));
					var subKey = string.Join(";", r.Subrules.Select(s =>
						$"{(s.IsPrefix ? "P" : "S")}:{s.InsertShape}:{s.RequiredEnvironments.Count}:{SigOrEmpty(alloSigs, s.Id)}"));
					return (slotKey, r.RequiredPartOfSpeechId, r.OutputPartOfSpeechId, subKey, MorphSig: SigOrEmpty(morphSigs, r.Id));
				})
				.Where(g => g.Count() > 1);

			foreach (var group in groups)
			{
				var members = group.ToList();
				if (members.Select(r => Bucket(msaGroupOf, r.Id)).Distinct(StringComparer.Ordinal).Count() <= 1)
					continue;
				var ids = string.Join(",", members.Select(r => r.Id));
				var kind = string.IsNullOrEmpty(group.Key.MorphSig) ? "AllomorphCoOccurrenceRule" : "co-occurrence rule";
				throw new GrammarAuthorException(
					$"author.msa-copies: affix rules [{string.Join(", ", members.Select(r => r.Id))}] in slot \"{group.Key.slotKey}\" share POS, subrule shapes, and identical {kind} bindings " +
					$"(HCLoader emits one rule per MSA of the same affix entry); pass --msa-copies {ids}");
			}
		}

		private static void CheckStemMsaCopies(
			GrammarModel grammar,
			IReadOnlyDictionary<string, int> msaGroupOf,
			IReadOnlyDictionary<string, string> variantOf,
			IReadOnlyDictionary<string, string> alloSigs,
			IReadOnlyDictionary<string, string> morphSigs,
			IReadOnlyDictionary<string, int> entryIndex)
		{
			var entryById = grammar.LexicalEntries.ToDictionary(e => e.Id, StringComparer.Ordinal);
			var groups = grammar.LexicalEntries
				.Where(e => !e.InCliticsStratum && e.Allomorphs.Count == 1
					&& e.Allomorphs[0].RequiredEnvironments.Count == 0
					&& (alloSigs.ContainsKey(e.Allomorphs[0].Id) || morphSigs.ContainsKey(e.Id)))
				.GroupBy(e => (
					e.Allomorphs[0].Shape,
					AlloSig: SigOrEmpty(alloSigs, e.Allomorphs[0].Id),
					MorphSig: SigOrEmpty(morphSigs, e.Id)))
				.Where(g => g.Count() > 1 && g.Select(e => e.PartOfSpeechId).Distinct(StringComparer.Ordinal).Count() > 1);

			foreach (var group in groups)
			{
				var members = group.ToList();
				// Order by LexicalEntries index so CreateStemEntries sees group[0] before its copies.
				var ownerIds = members
					.Select(e => variantOf.TryGetValue(e.Id, out var mainId) ? mainId : e.Id)
					.Distinct(StringComparer.Ordinal)
					.OrderBy(id => entryIndex.TryGetValue(id, out var idx) ? idx : int.MaxValue)
					.ToList();
				if (ownerIds.Select(id => Bucket(msaGroupOf, id)).Distinct(StringComparer.Ordinal).Count() <= 1)
					continue;
				// ValidateMsaCopyGroups requires single-allomorph owners sharing one shape.
				var owners = ownerIds.Select(id => entryById.TryGetValue(id, out var e) ? e : null).ToList();
				if (owners.Any(o => o == null || o.InCliticsStratum || o.Allomorphs.Count != 1 || o.Allomorphs[0].RequiredEnvironments.Count != 0)
					|| owners.Select(o => o.Allomorphs[0].Shape).Distinct(StringComparer.Ordinal).Count() > 1)
					continue;
				var kind = string.IsNullOrEmpty(group.Key.MorphSig) ? "AllomorphCoOccurrenceRule" : "co-occurrence rule";
				throw new GrammarAuthorException(
					$"author.msa-copies: stem entries [{string.Join(", ", members.Select(e => e.Id))}] share shape \"{group.Key.Shape}\" across multiple parts of speech with identical {kind} bindings " +
					$"(HCLoader emits one copy per MSA of the same entry); pass --msa-copies {string.Join(",", ownerIds)}");
			}
		}

		// Same-shape variants of cross-POS same-shape mains emit two LexEntryRefs unless mains are merged.
		private static void CheckVariantMainMsaCopies(
			GrammarModel grammar,
			IReadOnlyDictionary<string, int> msaGroupOf,
			IReadOnlyDictionary<string, string> variantOf,
			IReadOnlyDictionary<string, int> entryIndex)
		{
			var entryById = grammar.LexicalEntries.ToDictionary(e => e.Id, StringComparer.Ordinal);
			var pairs = new List<(LexicalEntryModel Variant, LexicalEntryModel Main)>();
			foreach (var kv in variantOf)
			{
				if (!entryById.TryGetValue(kv.Key, out var variant) || !entryById.TryGetValue(kv.Value, out var main))
					continue;
				if (variant.InCliticsStratum || main.InCliticsStratum)
					continue;
				if (variant.Allomorphs.Count != 1 || main.Allomorphs.Count != 1
					|| variant.Allomorphs[0].RequiredEnvironments.Count != 0
					|| main.Allomorphs[0].RequiredEnvironments.Count != 0)
					continue;
				pairs.Add((variant, main));
			}

			var groups = pairs
				.GroupBy(p => (VariantShape: p.Variant.Allomorphs[0].Shape, MainShape: p.Main.Allomorphs[0].Shape))
				.Where(g => g.Select(p => p.Main.Id).Distinct(StringComparer.Ordinal).Count() > 1
					&& g.Select(p => p.Main.PartOfSpeechId).Distinct(StringComparer.Ordinal).Count() > 1);

			foreach (var group in groups)
			{
				// Order by LexicalEntries index so CreateStemEntries sees group[0] before its copies.
				var mains = group
					.Select(p => p.Main.Id)
					.Distinct(StringComparer.Ordinal)
					.OrderBy(id => entryIndex[id])
					.ToList();
				if (mains.Select(id => Bucket(msaGroupOf, id)).Distinct(StringComparer.Ordinal).Count() <= 1)
					continue;
				var variants = group.Select(p => p.Variant.Id).Distinct(StringComparer.Ordinal).ToList();
				throw new GrammarAuthorException(
					$"author.msa-copies: main entries [{string.Join(", ", mains)}] (shape \"{group.Key.MainShape}\") have variants [{string.Join(", ", variants)}] sharing shape \"{group.Key.VariantShape}\" " +
					$"(omitting --msa-copies creates one LexEntryRef per main entry instead of sharing one); pass --msa-copies {string.Join(",", mains)}");
			}
		}

		// HCLoader copies every MoAlloAdhocProhib onto each environment copy of one affix allomorph.
		private static void CheckMissingEnvCopies(
			GrammarModel grammar,
			IReadOnlyList<IReadOnlyList<string>> envCopyGroups)
		{
			var envGroupOf = BuildGroupMap(envCopyGroups);
			var alloSigs = BuildBindingSignatures(grammar.AllomorphCoOccurrenceRules);

			foreach (var rule in grammar.MorphologicalRules.Values.Where(r => !r.IsClitic && r.Subrules.Count > 1 && !r.Subrules[0].IsCircumfix))
			{
				var groups = rule.Subrules
					.Where(s => s.RequiredEnvironments.Count > 0 && alloSigs.ContainsKey(s.Id))
					.GroupBy(s => (s.IsPrefix, s.InsertShape, BindingSig: alloSigs[s.Id]))
					.Where(g => g.Count() > 1);

				foreach (var group in groups)
				{
					var members = group.ToList();
					if (members.Select(s => Bucket(envGroupOf, s.Id)).Distinct(StringComparer.Ordinal).Count() <= 1)
						continue;
					var ids = string.Join(",", members.Select(s => s.Id));
					throw new GrammarAuthorException(
						$"author.env-copies: rule \"{rule.Id}\" has environment-bearing subrules [{string.Join(", ", members.Select(s => s.Id))}] sharing shape \"{group.Key.InsertShape}\" with identical AllomorphCoOccurrenceRule bindings " +
						$"(HCLoader emits one copy per environment of one affix allomorph); pass --env-copies {ids}");
				}
			}
		}

		private static Dictionary<string, int> BuildEntryIndex(IReadOnlyList<LexicalEntryModel> entries)
		{
			var index = new Dictionary<string, int>(StringComparer.Ordinal);
			for (var i = 0; i < entries.Count; i++)
				index[entries[i].Id] = i;
			return index;
		}

		private static Dictionary<string, int> BuildGroupMap(IReadOnlyList<IReadOnlyList<string>> groups)
		{
			var map = new Dictionary<string, int>(StringComparer.Ordinal);
			for (var i = 0; i < groups.Count; i++)
			{
				foreach (var id in groups[i])
					map[id] = i;
			}
			return map;
		}

		private static string Bucket(IReadOnlyDictionary<string, int> groupOf, string id) =>
			groupOf.TryGetValue(id, out var index) ? $"group:{index}" : $"solo:{id}";

		private static string SigOrEmpty(IReadOnlyDictionary<string, string> sigs, string id) =>
			sigs.TryGetValue(id, out var sig) ? sig : "";

		private static Dictionary<string, string> BuildBindingSignatures(IReadOnlyList<CoOccurrenceRuleModel> rules)
		{
			var byId = new Dictionary<string, List<string>>(StringComparer.Ordinal);
			void Add(string id, string entry)
			{
				if (!byId.TryGetValue(id, out var list))
				{
					list = new List<string>();
					byId[id] = list;
				}
				list.Add(entry);
			}

			foreach (var rule in rules)
			{
				var others = string.Join(",", rule.OtherIds);
				Add(rule.PrimaryId, $"P:{others}:{rule.Adjacency}:{rule.IsActive}");
				for (var i = 0; i < rule.OtherIds.Count; i++)
				{
					var maskedOthers = string.Join(",", rule.OtherIds.Select((id, j) => j == i ? "*" : id));
					Add(rule.OtherIds[i], $"O:{rule.PrimaryId}:{maskedOthers}:{rule.Adjacency}:{rule.IsActive}");
				}
			}

			var result = new Dictionary<string, string>(StringComparer.Ordinal);
			foreach (var kv in byId)
			{
				kv.Value.Sort(StringComparer.Ordinal);
				result[kv.Key] = string.Join("|", kv.Value);
			}
			return result;
		}
	}
}
