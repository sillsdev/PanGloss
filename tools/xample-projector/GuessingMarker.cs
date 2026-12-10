using System;
using System.IO;
using System.Text.RegularExpressions;

namespace XampleProjector
{
	/// <summary>Whether a fixture's words.yaml asks for root guessing, which FieldWorks has no mode for.</summary>
	internal static class GuessingMarker
	{
		private static readonly Regex TopKey = new Regex(@"^([A-Za-z_][\w-]*):", RegexOptions.IgnoreCase);
		private static readonly Regex GuessRoots = new Regex(@"^\s+GuessRoots:\s*(true|false)\b", RegexOptions.IgnoreCase);
		private static readonly Regex WordGuess = new Regex(@"^\s+(?:-\s+)?guess:\s*true\b", RegexOptions.IgnoreCase);

		/// <summary>
		/// A run guesses when its morpher sets GuessRoots true or, with no GuessRoots, when a word row has `guess: true`
		/// (conformance PROTOCOL.md section 3). A named variant never inherits the default run's settings (section 8), so a
		/// GuessRoots true under `variants` counts on its own. Scoped by top-level key; the file is scanned, not parsed, because
		/// the tool carries no YAML parser.
		/// </summary>
		internal static bool IsOn(string wordsYaml)
		{
			if (string.IsNullOrEmpty(wordsYaml))
				return false;
			string section = null;
			bool defaultExplicit = false, defaultSetting = false, defaultWordGuess = false;
			foreach (var line in wordsYaml.Split('\n'))
			{
				var top = TopKey.Match(line);
				if (top.Success)
				{
					section = top.Groups[1].Value;
					continue;
				}
				var setting = GuessRoots.Match(line);
				if (setting.Success)
				{
					var value = string.Equals(setting.Groups[1].Value, "true", StringComparison.OrdinalIgnoreCase);
					if (section == "variants")
					{
						if (value)
							return true;
					}
					else
					{
						defaultExplicit = true;
						defaultSetting = value;
					}
				}
				else if (section != "variants" && WordGuess.IsMatch(line))
					defaultWordGuess = true;
			}
			return defaultExplicit ? defaultSetting : defaultWordGuess;
		}

		/// <summary>Reads guessing from the words.yaml beside the grammar, only when asked (a grammar with no pattern root never asks); a missing or unreadable file refuses.</summary>
		internal static Func<bool> ForGrammar(string grammarPath)
		{
			return () =>
			{
				var wordsPath = Path.Combine(Path.GetDirectoryName(Path.GetFullPath(grammarPath)), "words.yaml");
				string text;
				try
				{
					text = File.ReadAllText(wordsPath);
				}
				catch (Exception ex) when (ex is IOException || ex is UnauthorizedAccessException)
				{
					throw new GrammarAuthorException(
						$"the grammar has a natural-class pattern root, and \"{wordsPath}\" cannot be read ({ex.GetType().Name}), so author cannot tell whether the fixture guesses roots (unsupported). " +
						"Why: FieldWorks has no guessing mode, so a fixture that guesses roots verifies wrong, and the guessing setting lives only in words.yaml beside grammar.xml. " +
						"Fix: put the fixture's words.yaml beside grammar.xml, or write the pattern root as a literal segment sequence.");
				}
				return IsOn(text);
			};
		}
	}
}
