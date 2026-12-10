using System.Collections.Generic;
using System.Linq;

namespace XampleProjector
{
	/// <summary>
	/// Builds a FieldWorks-style `IPhEnvironment.StringRepresentation` string ("/ [C] _ #") from an
	/// already-validated <see cref="EnvironmentModel"/>. Natural-class terms render as
	/// "[Abbreviation]" (HCLoader resolves an environment's bracketed text against a natural
	/// class's Abbreviation, not its Name -- see the "any stem pattern" research note), literal
	/// segments render as their first declared representation, an optional term is parenthesized,
	/// and a word-boundary anchor glues (no space) to the adjacent term nearest that edge, or
	/// stands alone if that side has no other term -- both shapes are attested in
	/// HCLoaderTests.cs's own environment strings ("/ [V] _ #", "/ #[C] _ [C]").
	/// </summary>
	internal static class FieldWorksEnvironmentSyntax
	{
		/// <summary>Characters that split or end a token of an environment string.</summary>
		private static readonly char[] ReservedInAbbreviation = { '_', '#', '[', ']', '(', ')' };

		/// <summary>
		/// The Abbreviation a natural class is authored with. HCLoader.SplitEnvironment splits the whole environment text on
		/// '_' (HCLoader.cs:2309-2315) and TokenizeContext ends tokens at '#', '[' and '(' (HCLoader.cs:2469-2510), so a class
		/// named "nc_ei" would break "[nc_ei]" in two; each reserved character becomes '-'. Two classes whose abbreviations
		/// then coincide are refused by GrammarParser (HCLoader keys its lookup by Abbreviation, HCLoader.cs:103).
		/// </summary>
		internal static string Abbreviation(string name)
		{
			var chars = name.ToCharArray();
			for (var i = 0; i < chars.Length; i++)
				if (System.Array.IndexOf(ReservedInAbbreviation, chars[i]) >= 0)
					chars[i] = '-';
			return new string(chars);
		}

		/// <summary>True when a segment representation survives being written into an environment string unchanged.</summary>
		internal static bool IsSafeInEnvironment(string representation) =>
			representation.Length > 0 && representation.IndexOfAny(ReservedInAbbreviation) < 0 && representation.IndexOf(' ') < 0;

		internal static string Build(EnvironmentModel env, IReadOnlyDictionary<string, string> naturalClassAbbreviations,
			IReadOnlyDictionary<string, string> segmentRepresentations)
		{
			var left = BuildSide(env.LeftTerms, env.LeftAnchoredAtWordStart, isLeftSide: true, naturalClassAbbreviations, segmentRepresentations);
			var right = BuildSide(env.RightTerms, env.RightAnchoredAtWordEnd, isLeftSide: false, naturalClassAbbreviations, segmentRepresentations);
			var result = "/ ";
			if (left.Length > 0)
				result += left + " ";
			result += "_";
			if (right.Length > 0)
				result += " " + right;
			return result;
		}

		private static string BuildSide(IReadOnlyList<EnvironmentTerm> terms, bool anchored, bool isLeftSide,
			IReadOnlyDictionary<string, string> naturalClassAbbreviations, IReadOnlyDictionary<string, string> segmentRepresentations)
		{
			var tokens = terms.Select(t => FormatTerm(t, naturalClassAbbreviations, segmentRepresentations)).ToList();
			if (!anchored)
				return string.Join(" ", tokens);
			if (tokens.Count == 0)
				return "#";
			if (isLeftSide)
				tokens[0] = "#" + tokens[0];
			else
				tokens[tokens.Count - 1] = tokens[tokens.Count - 1] + "#";
			return string.Join(" ", tokens);
		}

		private static string FormatTerm(EnvironmentTerm term, IReadOnlyDictionary<string, string> naturalClassAbbreviations,
			IReadOnlyDictionary<string, string> segmentRepresentations)
		{
			var text = term.NaturalClassId != null
				? "[" + naturalClassAbbreviations[term.NaturalClassId] + "]"
				: segmentRepresentations[term.LiteralSegmentId];
			return term.Optional ? "(" + text + ")" : text;
		}
	}
}
