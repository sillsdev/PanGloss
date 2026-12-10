using System;
using System.Runtime.ExceptionServices;
using System.Threading;

namespace XampleProjector
{
	internal enum BudgetVerdict
	{
		Done,
		TimedOut,
		OverMemory,
		/// <summary>The search ignored the abort; it may still be running and the engine it shares is no longer safe to use.</summary>
		WorkerStuck,
	}

	/// <summary>
	/// Runs one unit of work under an explicit time and memory budget. With neither limit it runs inline. With a limit it runs on a
	/// background worker; when the budget is spent the worker is abandoned (it keeps running until the process exits) and the caller
	/// gets a verdict it must report as a failure, never as a result.
	/// Memory is the growth of the managed heap over a baseline taken after a full collection when the word starts, so what earlier words
	/// left behind (the CLR keeps its pages) is not charged to this one. It is sampled every poll interval, so the cap is approximate.
	/// Only managed-heap growth is counted: a search that grows native memory is not stopped by the cap, only by the time budget.
	/// </summary>
	internal static class WordBudget
	{
		internal static BudgetVerdict Run<T>(Func<T> work, int? timeoutSeconds, int? maxMemoryMb, out T result,
			Func<long> heapMb = null, int pollMilliseconds = 50)
		{
			if (timeoutSeconds == null && maxMemoryMb == null)
			{
				result = work();
				return BudgetVerdict.Done;
			}

			heapMb = heapMb ?? CurrentHeapMb;
			GC.Collect();
			GC.WaitForPendingFinalizers();
			GC.Collect();
			var baselineMb = heapMb();
			var outOfMemory = false;
			T value = default(T);
			ExceptionDispatchInfo failure = null;
			var worker = new Thread(() =>
			{
				try
				{
					value = work();
				}
				catch (OutOfMemoryException)
				{
					outOfMemory = true;
				}
				catch (Exception ex)
				{
					failure = ExceptionDispatchInfo.Capture(ex);
				}
			})
			{ IsBackground = true };
			var clock = System.Diagnostics.Stopwatch.StartNew();
			worker.Start();
			while (!worker.Join(pollMilliseconds))
			{
				if (timeoutSeconds != null && clock.Elapsed.TotalSeconds >= timeoutSeconds.Value)
				{
					result = default(T);
					return Abandon(worker) ? BudgetVerdict.TimedOut : BudgetVerdict.WorkerStuck;
				}
				if (maxMemoryMb != null && heapMb() - baselineMb > maxMemoryMb.Value)
				{
					result = default(T);
					return Abandon(worker) ? BudgetVerdict.OverMemory : BudgetVerdict.WorkerStuck;
				}
			}
			if (outOfMemory)
			{
				result = default(T);
				return BudgetVerdict.OverMemory;
			}
			failure?.Throw();
			result = value;
			return BudgetVerdict.Done;
		}

		/// <summary>Names the word that spent its budget and every word after it, none of which was checked.</summary>
		internal static string NotVerifiedMessage(BudgetVerdict verdict, System.Collections.Generic.IReadOnlyList<string> words, int index,
			int? timeoutSeconds, int? maxMemoryMb)
		{
			if (verdict == BudgetVerdict.WorkerStuck)
				return $"word \"{words[index]}\" not verified: the search did not stop when aborted, so the run is stopped; words not verified: "
					+ string.Join(", ", System.Linq.Enumerable.Skip(words, index));
			// With only a time budget set, the one way to land here is the search throwing OutOfMemoryException: there is no cap to name.
			var spent = verdict == BudgetVerdict.TimedOut ? $"exceeded {timeoutSeconds} s"
				: maxMemoryMb == null ? "ran out of memory (OutOfMemoryException; no --max-memory-mb cap was set)"
				: $"exceeded {maxMemoryMb} MB of heap growth";
			var notVerified = string.Join(", ", System.Linq.Enumerable.Skip(words, index));
			return $"word \"{words[index]}\" not verified: {spent}; words not verified: {notVerified}";
		}

		/// <summary>
		/// The failure for a word whose outcome disagrees with its expectation, or null when they agree: a word that hits a limit it was not
		/// expected to hit is not verified, and a word expected to hit one that finishes instead is a mismatch.
		/// </summary>
		internal static string LimitFailure(bool expectsLimit, BudgetVerdict verdict, int actual, System.Collections.Generic.IReadOnlyList<string> words,
			int index, int? timeoutSeconds, int? maxMemoryMb)
		{
			if (verdict == BudgetVerdict.WorkerStuck || (verdict != BudgetVerdict.Done && !expectsLimit))
				return NotVerifiedMessage(verdict, words, index, timeoutSeconds, maxMemoryMb);
			if (verdict == BudgetVerdict.Done && expectsLimit)
				return $"expected resource-limit for \"{words[index]}\", got {actual} analyses";
			return null;
		}

		/// <summary>
		/// On .NET Framework the search is aborted so its memory can be collected, and false means it did not stop (the caller must end the run,
		/// never reuse the engine it shares). Elsewhere the search runs on until the process exits and this reports true.
		/// </summary>
		private static bool Abandon(Thread worker)
		{
#if NETFRAMEWORK
			worker.Abort();
			return worker.Join(5000);
#else
			return true;
#endif
		}

		private static long CurrentHeapMb() => GC.GetTotalMemory(false) / (1024 * 1024);
	}
}
