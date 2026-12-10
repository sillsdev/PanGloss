using System;

namespace XampleProjector
{
	/// <summary>
	/// The morph boundary HCLoader adds to an affix allomorph's form. A prefix form <c>f</c> becomes the inserted shape <c>f+</c> (HCLoader.cs:1649; the
	/// prefix half of a circumfix, :1358), a suffix form <c>f</c> becomes <c>+f</c> (:1623; the suffix half, :1360), an infix <c>+f+</c> (:1597); the same
	/// code serves slot and derivational rules (both go through LoadAffixProcessAllomorphs) and an enclitic (:1623). A form authored with its own boundary
	/// is therefore projected with two, so the fixture's own boundary at the attaching edge is stripped before authoring and the projection puts it back.
	/// </summary>
	internal static class AffixBoundary
	{
		/// <summary>
		/// The form to author for a fixture's inserted shape: the shape without the one boundary HCLoader adds at the attaching edge (a trailing "+" for a
		/// prefix, a leading "+" for a suffix). A shape that has no such boundary is authored as is, and the projection then carries one the fixture lacks.
		/// A shape with any other "+", or no segments after stripping, is refused rather than guessed.
		/// </summary>
		internal static string Form(string shape, bool prefix, string label)
		{
			var core = shape ?? "";
			if (prefix ? core.EndsWith("+", StringComparison.Ordinal) : core.StartsWith("+", StringComparison.Ordinal))
				core = prefix ? core.Substring(0, core.Length - 1) : core.Substring(1);
			if (core.Contains("+"))
				throw new GrammarAuthorException($"{label}: inserted shape \"{shape}\" has more morph boundaries than the one HCLoader adds at the {(prefix ? "trailing" : "leading")} edge of a {(prefix ? "prefix" : "suffix")} form (HCLoader.cs:{(prefix ? 1649 : 1623)}), so it cannot be authored as one affix form (unsupported)");
			if (core.Length == 0)
				throw new GrammarAuthorException($"{label}: inserted shape \"{shape}\" has no segments besides the morph boundary (unsupported -- an empty affix form is not authored)");
			return core;
		}

		/// <summary>The InsertSegments text the projected HC XML must carry: the form plus the boundary HCLoader adds.</summary>
		internal static string Projected(string shape, bool prefix, string label)
		{
			var form = Form(shape, prefix, label);
			return prefix ? form + "+" : "+" + form;
		}
	}
}
