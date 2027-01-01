using System;
using System.Diagnostics;
using System.Runtime.ExceptionServices;
using System.Threading;

namespace XampleProjector
{
	internal enum BudgetVerdict
	{
		Done,
		TimedOut,
		CpuTimedOut,
		OverMemory,
		/// <summary>The search ignored the abort; it may still be running and the engine it shares is no longer safe to use.</summary>
		WorkerStuck,
	}

	/// <summary>
	/// Runs one unit of work under an explicit wall-clock, CPU-time, and memory budget. With no limit it runs inline (still recording
	/// elapsed process CPU time). With any limit it runs on a background worker; when a budget is spent the worker is abandoned (it keeps
	/// running until the process exits) and the caller gets a verdict it must report as a failure, never as a result.
	/// CPU time is the delta of process CPU time (<see cref="Process.TotalProcessorTime"/>) over a baseline taken after the pre-word GC,
	/// so work from earlier words is not charged and scheduling stalls on a loaded machine do not trip the CPU budget; it also captures
	/// parallel threads spawned by Machine's search. It is checked both during polling and once more when the worker finishes so a short
	/// multi-threaded CPU burst cannot slip past the poll interval.
	/// Memory is the growth of the managed heap over a baseline taken after a full collection when the word starts, so what earlier words
	/// left behind (the CLR keeps its pages) is not charged to this one. It is sampled every poll interval, so the cap is approximate.
	/// Only managed-heap growth is counted: a search that grows native memory is not stopped by the cap, only by a time budget.
	/// </summary>
	internal static class WordBudget
	{
		/// <summary>
		/// Minimum interval between <see cref="Process.TotalProcessorTime"/> polls while a worker is running.
		/// Because <c>--word-cpu-seconds</c> is in whole seconds (&gt;= 1 s), polling faster than 200 ms adds measurable
		/// <c>/proc</c> CPU overhead on Linux (especially during long stalls) while wall and memory checks stay at <c>pollMilliseconds</c>.
		/// </summary>
		private const int MinCpuPollMilliseconds = 200;

		internal static BudgetVerdict Run<T>(Func<T> work, int? timeoutSeconds, int? maxMemoryMb, out T result,
			Func<long> heapMb = null, int pollMilliseconds = 50)
			=> Run(work, timeoutSeconds, null, maxMemoryMb, out result, out _, heapMb, null, pollMilliseconds);

		internal static BudgetVerdict Run<T>(Func<T> work, int? timeoutSeconds, int? wordCpuSeconds, int? maxMemoryMb, out T result,
			out double cpuSecondsElapsed, Func<long> heapMb = null, Func<TimeSpan> cpuTime = null, int pollMilliseconds = 50)
		{
			var ownedProcess = cpuTime == null ? Process.GetCurrentProcess() : null;
			using (ownedProcess)
			{
				Func<TimeSpan> sampleCpu = cpuTime ?? (() =>
				{
					ownedProcess.Refresh();
					return ownedProcess.TotalProcessorTime;
				});
				if (timeoutSeconds == null && wordCpuSeconds == null && maxMemoryMb == null)
				{
					var startCpu = sampleCpu();
					try
					{
						result = work();
					}
					finally
					{
						cpuSecondsElapsed = NonNegativeDeltaSeconds(sampleCpu(), startCpu);
					}
					return BudgetVerdict.Done;
				}

				heapMb = heapMb ?? CurrentHeapMb;
				GC.Collect();
				GC.WaitForPendingFinalizers();
				GC.Collect();
				var baselineMb = heapMb();
				var baselineCpu = sampleCpu();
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
				var cpuPollIntervalMs = Math.Max(pollMilliseconds, MinCpuPollMilliseconds);
				var nextCpuPollMs = (long)cpuPollIntervalMs;
				var clock = Stopwatch.StartNew();
				worker.Start();
				while (!worker.Join(pollMilliseconds))
				{
					if (wordCpuSeconds != null && clock.ElapsedMilliseconds >= nextCpuPollMs)
					{
						var currentCpuSeconds = NonNegativeDeltaSeconds(sampleCpu(), baselineCpu);
						nextCpuPollMs = clock.ElapsedMilliseconds + cpuPollIntervalMs;
						if (currentCpuSeconds >= wordCpuSeconds.Value)
						{
							cpuSecondsElapsed = currentCpuSeconds;
							result = default(T);
							return Abandon(worker) ? BudgetVerdict.CpuTimedOut : BudgetVerdict.WorkerStuck;
						}
					}
					if (timeoutSeconds != null && clock.Elapsed.TotalSeconds >= timeoutSeconds.Value)
					{
						cpuSecondsElapsed = NonNegativeDeltaSeconds(sampleCpu(), baselineCpu);
						result = default(T);
						return Abandon(worker) ? BudgetVerdict.TimedOut : BudgetVerdict.WorkerStuck;
					}
					if (maxMemoryMb != null && heapMb() - baselineMb > maxMemoryMb.Value)
					{
						cpuSecondsElapsed = NonNegativeDeltaSeconds(sampleCpu(), baselineCpu);
						result = default(T);
						return Abandon(worker) ? BudgetVerdict.OverMemory : BudgetVerdict.WorkerStuck;
					}
				}
				cpuSecondsElapsed = NonNegativeDeltaSeconds(sampleCpu(), baselineCpu);
				if (outOfMemory)
				{
					result = default(T);
					return BudgetVerdict.OverMemory;
				}
				failure?.Throw();
				if (wordCpuSeconds != null && cpuSecondsElapsed >= wordCpuSeconds.Value)
				{
					result = default(T);
					return BudgetVerdict.CpuTimedOut;
				}
				result = value;
				return BudgetVerdict.Done;
			}
		}

		/// <summary>Names the word that spent its budget and every word after it, none of which was checked.</summary>
		internal static string NotVerifiedMessage(BudgetVerdict verdict, System.Collections.Generic.IReadOnlyList<string> words, int index,
			int? timeoutSeconds, int? maxMemoryMb)
			=> NotVerifiedMessage(verdict, words, index, timeoutSeconds, null, maxMemoryMb);

		internal static string NotVerifiedMessage(BudgetVerdict verdict, System.Collections.Generic.IReadOnlyList<string> words, int index,
			int? timeoutSeconds, int? wordCpuSeconds, int? maxMemoryMb)
		{
			if (verdict == BudgetVerdict.WorkerStuck)
				return $"word \"{words[index]}\" not verified: the search did not stop when aborted, so the run is stopped; words not verified: "
					+ string.Join(", ", System.Linq.Enumerable.Skip(words, index));
			// With only a time budget set, the one way to land here is the search throwing OutOfMemoryException: there is no cap to name.
			var spent = verdict == BudgetVerdict.CpuTimedOut ? $"exceeded {wordCpuSeconds} s CPU"
				: verdict == BudgetVerdict.TimedOut ? (wordCpuSeconds != null ? $"exceeded {timeoutSeconds} s wall" : $"exceeded {timeoutSeconds} s")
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
			=> LimitFailure(expectsLimit, verdict, actual, words, index, timeoutSeconds, null, maxMemoryMb);

		internal static string LimitFailure(bool expectsLimit, BudgetVerdict verdict, int actual, System.Collections.Generic.IReadOnlyList<string> words,
			int index, int? timeoutSeconds, int? wordCpuSeconds, int? maxMemoryMb)
		{
			if (verdict == BudgetVerdict.WorkerStuck || (verdict != BudgetVerdict.Done && !expectsLimit))
				return NotVerifiedMessage(verdict, words, index, timeoutSeconds, wordCpuSeconds, maxMemoryMb);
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

		private static double NonNegativeDeltaSeconds(TimeSpan current, TimeSpan baseline)
		{
			var delta = (current - baseline).TotalSeconds;
			return delta > 0 ? delta : 0;
		}
	}
}
