using System;
using System.Collections.Generic;
using System.Linq;

namespace XampleProjector
{
	/// <summary>What each expected word turned out to be, in the order it ran, and the one-line count of outcomes.</summary>
	internal sealed class EngineWordOutcome
	{
		internal List<KeyValuePair<string, string>> Words { get; } = new List<KeyValuePair<string, string>>();
		internal Dictionary<string, double> WordCpuSeconds { get; } = new Dictionary<string, double>();
		internal string BudgetMode { get; set; }
		internal string Summary { get; set; }
	}

	/// <summary>The per-word decisions of verify-parity's HC-engine check, kept apart from Machine so they can be tested.</summary>
	internal static class EngineWordCheck
	{
		internal const string SkippedCount = "skip";
		internal const int SkippedExpected = -1;
		internal const string ResourceLimitCount = "resource-limit";
		internal const int ResourceLimitExpected = -2;
		internal const string InfiniteLoopCount = "infinite-loop";
		/// <summary>Both the expectation of `WORD=infinite-loop` and the count `parse` returns for a word whose search threw Machine's InfiniteLoopException.</summary>
		internal const int InfiniteLoopMarker = -3;

		/// <summary>True when the exception, or every leaf of an AggregateException, satisfies the predicate: a loop bundled with a real fault is not a loop.</summary>
		internal static bool IsOnly(Exception ex, Func<Exception, bool> predicate) =>
			ex is AggregateException aggregate ? aggregate.Flatten().InnerExceptions.All(predicate) : predicate(ex);

		internal static string BudgetModeFor(int? wordTimeoutSeconds, int? wordCpuSeconds, int? maxMemoryMb)
		{
			var parts = new List<string>();
			if (wordCpuSeconds != null) parts.Add("cpu");
			if (wordTimeoutSeconds != null) parts.Add("wall");
			if (maxMemoryMb != null) parts.Add("memory");
			return parts.Count == 0 ? "none" : string.Join("+", parts);
		}

		/// <param name="outsideTable">True when the word has a character outside the character table (Machine refuses to segment it).</param>
		/// <param name="parse">Counts the word's analyses, or returns <see cref="InfiniteLoopMarker"/> when the search threw InfiniteLoopException; runs under the budget.</param>
		internal static EngineWordOutcome Run(IReadOnlyList<(string Word, int Count)> given, Func<string, bool> outsideTable, Func<string, int> parse,
			int? wordTimeoutSeconds, int? maxMemoryMb, Func<long> heapMb = null, int pollMilliseconds = 50)
			=> Run(given, outsideTable, parse, wordTimeoutSeconds, null, maxMemoryMb, heapMb, null, pollMilliseconds);

		internal static EngineWordOutcome Run(IReadOnlyList<(string Word, int Count)> given, Func<string, bool> outsideTable, Func<string, int> parse,
			int? wordTimeoutSeconds, int? wordCpuSeconds, int? maxMemoryMb, Func<long> heapMb = null, Func<TimeSpan> cpuTime = null, int pollMilliseconds = 50)
		{
			// Words expected to hit a limit run last: an abandoned search may leave the engine slow, and it must not trip the words that follow.
			var expectations = given.Where(e => e.Count != ResourceLimitExpected).Concat(given.Where(e => e.Count == ResourceLimitExpected)).ToList();
			var allWords = expectations.Select(e => e.Word).ToList();
			var outcome = new EngineWordOutcome { BudgetMode = BudgetModeFor(wordTimeoutSeconds, wordCpuSeconds, maxMemoryMb) };
			var verified = 0;
			var skippedWords = 0;
			var limitWords = 0;
			var loopWords = 0;
			for (var index = 0; index < expectations.Count; index++)
			{
				var (word, expectedCount) = expectations[index];
				// A word with a character outside the character table is not a zero-parse word: Machine refuses to build its shape,
				// and the suite records that as SKIPPED. `WORD=skip` expects exactly that refusal, and any other count expects none.
				var skipped = outsideTable(word);
				var actual = 0;
				if (!skipped)
				{
					var verdict = WordBudget.Run(() => parse(word), wordTimeoutSeconds, wordCpuSeconds, maxMemoryMb, out actual, out var cpuElapsedSeconds, heapMb, cpuTime, pollMilliseconds);
					outcome.WordCpuSeconds[word] = Math.Round(cpuElapsedSeconds, 6);
					// Each parse leaves its search graph garbage; collect it before the next word so peak memory is one word's, not the list's.
					GC.Collect();
					var limitFailure = WordBudget.LimitFailure(expectedCount == ResourceLimitExpected, verdict, actual, allWords, index, wordTimeoutSeconds, wordCpuSeconds, maxMemoryMb);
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
				if (skipped && (expectedCount == ResourceLimitExpected || expectedCount == InfiniteLoopMarker))
					throw new ParityMismatchException($"expected {(expectedCount == InfiniteLoopMarker ? InfiniteLoopCount : ResourceLimitCount)} for \"{word}\", but the word has a character outside the character table (skipped)");
				// FieldWorks' Machine loops forever on some words (Epenthesis rewrite subrule cap): that is its own outcome, never a pass
				// and never a crash, and only the word's own expectation can accept it.
				if (!skipped && actual == InfiniteLoopMarker)
				{
					if (expectedCount != InfiniteLoopMarker)
						throw new ParityMismatchException($"word \"{word}\": Machine threw InfiniteLoopException (a rewrite rule is stuck in an infinite loop), expected {(expectedCount == SkippedExpected ? "skip" : expectedCount.ToString())}");
					outcome.Words.Add(new KeyValuePair<string, string>(word, InfiniteLoopCount));
					loopWords++;
					continue;
				}
				if (!skipped && expectedCount == InfiniteLoopMarker)
					throw new ParityMismatchException($"expected infinite-loop for \"{word}\", got {actual} analyses");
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
			outcome.Summary = $"{verified} verified, {skippedWords} skipped, {limitWords} resource-limit" + (loopWords > 0 ? $", {loopWords} infinite-loop" : "");
			return outcome;
		}
	}
}
