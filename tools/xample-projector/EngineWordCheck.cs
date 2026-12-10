using System;
using System.Collections.Generic;
using System.Linq;

namespace XampleProjector
{
	/// <summary>What each expected word turned out to be, in the order it ran, and the one-line count of outcomes.</summary>
	internal sealed class EngineWordOutcome
	{
		internal List<KeyValuePair<string, string>> Words { get; } = new List<KeyValuePair<string, string>>();
		internal string Summary { get; set; }
	}

	/// <summary>The per-word decisions of verify-parity's HC-engine check, kept apart from Machine so they can be tested.</summary>
	internal static class EngineWordCheck
	{
		internal const string SkippedCount = "skip";
		internal const int SkippedExpected = -1;
		internal const string ResourceLimitCount = "resource-limit";
		internal const int ResourceLimitExpected = -2;

		/// <param name="outsideTable">True when the word has a character outside the character table (Machine refuses to segment it).</param>
		/// <param name="parse">Counts the word's analyses; runs under the budget.</param>
		internal static EngineWordOutcome Run(IReadOnlyList<(string Word, int Count)> given, Func<string, bool> outsideTable, Func<string, int> parse,
			int? wordTimeoutSeconds, int? maxMemoryMb, Func<long> heapMb = null, int pollMilliseconds = 50)
		{
			// Words expected to hit a limit run last: an abandoned search may leave the engine slow, and it must not trip the words that follow.
			var expectations = given.Where(e => e.Count != ResourceLimitExpected).Concat(given.Where(e => e.Count == ResourceLimitExpected)).ToList();
			var allWords = expectations.Select(e => e.Word).ToList();
			var outcome = new EngineWordOutcome();
			var verified = 0;
			var skippedWords = 0;
			var limitWords = 0;
			for (var index = 0; index < expectations.Count; index++)
			{
				var (word, expectedCount) = expectations[index];
				// A word with a character outside the character table is not a zero-parse word: Machine refuses to build its shape,
				// and the suite records that as SKIPPED. `WORD=skip` expects exactly that refusal, and any other count expects none.
				var skipped = outsideTable(word);
				var actual = 0;
				if (!skipped)
				{
					var verdict = WordBudget.Run(() => parse(word), wordTimeoutSeconds, maxMemoryMb, out actual, heapMb, pollMilliseconds);
					// Each parse leaves its search graph garbage; collect it before the next word so peak memory is one word's, not the list's.
					GC.Collect();
					var limitFailure = WordBudget.LimitFailure(expectedCount == ResourceLimitExpected, verdict, actual, allWords, index, wordTimeoutSeconds, maxMemoryMb);
					if (limitFailure != null)
						throw new ParityMismatchException(limitFailure);
					// `WORD=resource-limit` is its own outcome, never a pass.
					if (verdict != BudgetVerdict.Done)
					{
						outcome.Words.Add(new KeyValuePair<string, string>(word, ResourceLimitCount));
						limitWords++;
						continue;
					}
				}
				if (skipped && expectedCount == ResourceLimitExpected)
					throw new ParityMismatchException($"expected resource-limit for \"{word}\", but the word has a character outside the character table (skipped)");
				if (skipped != (expectedCount == SkippedExpected))
					throw new ParityMismatchException(skipped
						? $"expected {expectedCount} analyses for \"{word}\", but the word has a character outside the character table (skipped)"
						: $"expected \"{word}\" to be skipped (a character outside the character table), but it parsed to {actual} analyses");
				if (skipped)
				{
					outcome.Words.Add(new KeyValuePair<string, string>(word, SkippedCount));
					skippedWords++;
					continue;
				}
				if (actual != expectedCount)
					throw new ParityMismatchException($"expected {expectedCount} analyses for \"{word}\", found {actual}");
				outcome.Words.Add(new KeyValuePair<string, string>(word, actual.ToString()));
				verified++;
			}
			outcome.Summary = $"{verified} verified, {skippedWords} skipped, {limitWords} resource-limit";
			return outcome;
		}
	}
}
