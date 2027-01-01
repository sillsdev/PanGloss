using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Threading;
using Newtonsoft.Json.Linq;

namespace XampleProjector
{
	/// <summary>
	/// Unit tests for #1123: deterministic per-word CPU-time budget (<c>--word-cpu-seconds</c>)
	/// alongside the existing wall-clock (<c>--word-timeout-seconds</c>) and memory (<c>--max-memory-mb</c>) budgets.
	/// </summary>
	internal static class WordCpuBudgetTests
	{
		internal static void Run()
		{
			CliParsingAndValidation();
			WordBudgetCpuEvaluation();
			WordBudgetMessagesAndFailure();
			EngineWordCheckCpuWiring();
			EngineOnlyEndToEnd();
		}

		private static void CliParsingAndValidation()
		{
			var baseArgs = new[] { "verify-parity", "--engine-only", "--hc-xml", "a.hc.xml", "--expect", "tam=1" };

			var (ok, err) = Parse(baseArgs.Concat(new[] { "--word-cpu-seconds", "5" }).ToArray(), out _, out var wall, out var cpu, out var mem);
			ParserShapeTests.Check("cpu cli: --word-cpu-seconds 5 parses with wall and mem null",
				ok && cpu == 5 && wall == null && mem == null && err == "");

			(ok, err) = Parse(baseArgs.Concat(new[] { "--word-cpu-seconds", "5", "--word-timeout-seconds", "30", "--max-memory-mb", "512" }).ToArray(),
				out _, out wall, out cpu, out mem);
			ParserShapeTests.Check("cpu cli: coexists with --word-timeout-seconds and --max-memory-mb",
				ok && cpu == 5 && wall == 30 && mem == 512 && err == "");

			foreach (var bad in new[] { "0", "-3", "1.5", "abc", "" })
			{
				(ok, err) = Parse(baseArgs.Concat(new[] { "--word-cpu-seconds", bad }).ToArray(), out _, out _, out _, out _);
				ParserShapeTests.Check($"cpu cli: invalid value \"{bad}\" rejected naming --word-cpu-seconds",
					!ok && err.Contains("--word-cpu-seconds"));
			}

			var limitArgs = new[] { "verify-parity", "--engine-only", "--hc-xml", "a.hc.xml", "--expect", "tam=resource-limit" };
			(ok, err) = Parse(limitArgs.Concat(new[] { "--word-cpu-seconds", "10" }).ToArray(), out _, out wall, out cpu, out mem);
			ParserShapeTests.Check("cpu cli: resource-limit expectation accepted with --word-cpu-seconds alone",
				ok && cpu == 10 && wall == null && mem == null);

			(ok, err) = Parse(limitArgs, out _, out _, out _, out _);
			ParserShapeTests.Check("cpu cli: resource-limit with no budget refused naming --word-cpu-seconds",
				!ok && err.Contains("--word-cpu-seconds") && err.Contains("--word-timeout-seconds") && err.Contains("--max-memory-mb"));
		}

		private static void WordBudgetCpuEvaluation()
		{
			// Absolute process CPU time is excluded via per-word baseline (like heap memory).
			var highBase = 100.0;
			var highBaseCalls = 0;
			var verdict = WordBudget.Run(() => 42, null, 1, null, out var result, out var cpuElapsed,
				heapMb: () => 0,
				cpuTime: () => TimeSpan.FromSeconds(highBase + (Interlocked.Increment(ref highBaseCalls) > 1 ? 0.5 : 0.0)),
				pollMilliseconds: 20);
			ParserShapeTests.Check("cpu budget: high absolute CPU time with 0.5s delta stays Done",
				verdict == BudgetVerdict.Done && result == 42 && Math.Abs(cpuElapsed - 0.5) < 1e-6);

			// Polling catches CPU overrun while the worker is still running.
			var release = new ManualResetEventSlim(false);
			var cpuSeconds = 0.0;
			verdict = WordBudget.Run(() => { release.Wait(); return 1; }, null, 1, null, out _, out cpuElapsed,
				heapMb: () => 0,
				cpuTime: () => TimeSpan.FromSeconds(cpuSeconds += 0.6),
				pollMilliseconds: 20);
			release.Set();
			ParserShapeTests.Check("cpu budget: polling trips CpuTimedOut once delta >= budget",
				verdict == BudgetVerdict.CpuTimedOut && cpuElapsed >= 1.0);

			// Post-word delta catches a burst that finishes before the next poll (e.g. multi-threaded ParseWord).
			var postClock = 0.0;
			verdict = WordBudget.Run(() => { postClock = 1.4; return 9; }, null, 1, null, out var postResult, out cpuElapsed,
				heapMb: () => 0,
				cpuTime: () => TimeSpan.FromSeconds(postClock),
				pollMilliseconds: 5000);
			ParserShapeTests.Check("cpu budget: post-word delta >= budget returns CpuTimedOut without WorkerStuck",
				verdict == BudgetVerdict.CpuTimedOut && postResult == 0 && Math.Abs(cpuElapsed - 1.4) < 1e-6);

			// Non-monotonic clock delta is clamped to zero (never negative).
			var revCalls = 0;
			verdict = WordBudget.Run(() => 3, null, 1, null, out _, out cpuElapsed,
				heapMb: () => 0,
				cpuTime: () => TimeSpan.FromSeconds(Interlocked.Increment(ref revCalls) == 1 ? 10.0 : 9.5),
				pollMilliseconds: 20);
			ParserShapeTests.Check("cpu budget: non-monotonic CPU clock clamps elapsed to zero",
				verdict == BudgetVerdict.Done && cpuElapsed == 0.0);

			// Core #1123 guarantee: a wall-clock sleep/stall longer than the CPU budget does NOT trip it.
			// Use a 2s CPU budget so .NET background tiered-JIT activity during the sleep cannot flake the check.
			verdict = WordBudget.Run(() => { Thread.Sleep(2300); return 77; }, null, 2, null, out var sleepResult, out cpuElapsed,
				heapMb: () => 0, cpuTime: null, pollMilliseconds: 200);
			ParserShapeTests.Check($"cpu budget: 2.3s wall-clock sleep stays Done under 2s CPU budget (measured {cpuElapsed:F3}s CPU)",
				verdict == BudgetVerdict.Done && sleepResult == 77 && cpuElapsed < 2.0);

			// Wall-only mode preserves existing wall-clock behavior.
			var wallRelease = new ManualResetEventSlim(false);
			verdict = WordBudget.Run(() => { wallRelease.Wait(); return 1; }, 1, null, null, out _, out _,
				heapMb: () => 0, cpuTime: () => TimeSpan.Zero, pollMilliseconds: 20);
			wallRelease.Set();
			ParserShapeTests.Check("cpu budget: wall-only mode returns TimedOut on stall",
				verdict == BudgetVerdict.TimedOut);

			// Both-set mode: CPU limit trips first.
			var bothCpuRelease = new ManualResetEventSlim(false);
			var bothCpu = 0.0;
			verdict = WordBudget.Run(() => { bothCpuRelease.Wait(); return 1; }, 10, 1, null, out _, out cpuElapsed,
				heapMb: () => 0,
				cpuTime: () => TimeSpan.FromSeconds(bothCpu += 0.6),
				pollMilliseconds: 20);
			bothCpuRelease.Set();
			ParserShapeTests.Check("cpu budget: both-set mode returns CpuTimedOut when CPU hits first",
				verdict == BudgetVerdict.CpuTimedOut && cpuElapsed >= 1.0);

			// Both-set mode: Wall limit trips first.
			var bothWallRelease = new ManualResetEventSlim(false);
			verdict = WordBudget.Run(() => { bothWallRelease.Wait(); return 1; }, 1, 10, null, out _, out cpuElapsed,
				heapMb: () => 0,
				cpuTime: () => TimeSpan.FromSeconds(0.1),
				pollMilliseconds: 20);
			bothWallRelease.Set();
			ParserShapeTests.Check("cpu budget: both-set mode returns TimedOut when wall hits first",
				verdict == BudgetVerdict.TimedOut && cpuElapsed == 0.0);

			// Inline (no budgets) still measures CPU elapsed.
			var inlineClock = 0.0;
			verdict = WordBudget.Run(() => { inlineClock = 0.25; return 11; }, null, null, null, out var inlineResult, out cpuElapsed,
				cpuTime: () => TimeSpan.FromSeconds(inlineClock));
			ParserShapeTests.Check("cpu budget: inline path (no budgets) returns Done and records CPU elapsed",
				verdict == BudgetVerdict.Done && inlineResult == 11 && Math.Abs(cpuElapsed - 0.25) < 1e-6);
		}

		private static void WordBudgetMessagesAndFailure()
		{
			var words = new[] { "kita", "motu", "pase" };

			var cpuMsg = WordBudget.NotVerifiedMessage(BudgetVerdict.CpuTimedOut, words, 1, null, 15, null);
			ParserShapeTests.Check("cpu message: names word, CPU budget, and trailing unverified words",
				cpuMsg.Contains("\"motu\" not verified") && cpuMsg.Contains("exceeded 15 s CPU") && cpuMsg.Contains("words not verified: motu, pase") && !cpuMsg.Contains("kita"));

			var wallOnlyMsg = WordBudget.NotVerifiedMessage(BudgetVerdict.TimedOut, words, 1, 30, null, null);
			ParserShapeTests.Check("cpu message: wall-only keeps exact \"exceeded 30 s\" message",
				wallOnlyMsg.Contains("exceeded 30 s") && !wallOnlyMsg.Contains("wall") && !wallOnlyMsg.Contains("CPU"));

			var bothWallMsg = WordBudget.NotVerifiedMessage(BudgetVerdict.TimedOut, words, 1, 30, 15, null);
			ParserShapeTests.Check("cpu message: both-set wall trip explicitly notes wall",
				bothWallMsg.Contains("exceeded 30 s wall") && !bothWallMsg.Contains("CPU"));

			var bothCpuMsg = WordBudget.NotVerifiedMessage(BudgetVerdict.CpuTimedOut, words, 1, 30, 15, null);
			ParserShapeTests.Check("cpu message: both-set CPU trip explicitly notes CPU",
				bothCpuMsg.Contains("exceeded 15 s CPU") && !bothCpuMsg.Contains("wall"));

			ParserShapeTests.Check("cpu message: LimitFailure accepts expected CpuTimedOut",
				WordBudget.LimitFailure(true, BudgetVerdict.CpuTimedOut, 0, words, 1, null, 15, null) == null);

			var unexpectedCpu = WordBudget.LimitFailure(false, BudgetVerdict.CpuTimedOut, 0, words, 1, 30, 15, null);
			ParserShapeTests.Check("cpu message: LimitFailure fails unexpected CpuTimedOut naming CPU",
				unexpectedCpu != null && unexpectedCpu.Contains("exceeded 15 s CPU"));

			ParserShapeTests.Check("cpu message: WorkerStuck still fails even when limit is expected",
				WordBudget.LimitFailure(true, BudgetVerdict.WorkerStuck, 0, words, 1, 30, 15, null) != null);
		}

		private static void EngineWordCheckCpuWiring()
		{
			bool Outside(string word) => word == "xqz";

			ParserShapeTests.Check("budget mode labels are deterministic",
				EngineWordCheck.BudgetModeFor(null, null, null) == "none"
				&& EngineWordCheck.BudgetModeFor(null, 5, null) == "cpu"
				&& EngineWordCheck.BudgetModeFor(10, null, null) == "wall"
				&& EngineWordCheck.BudgetModeFor(10, 5, null) == "cpu+wall"
				&& EngineWordCheck.BudgetModeFor(null, null, 512) == "memory"
				&& EngineWordCheck.BudgetModeFor(10, 5, 512) == "cpu+wall+memory");

			// Expected resource-limit hitting CPU budget is recorded as resource-limit; skipped word has no CPU entry.
			var cpuClock = 0.0;
			var given = new List<(string, int)> { ("cpuhog", -2), ("kita", 1), ("xqz", -1) };
			var outcome = EngineWordCheck.Run(given, Outside, w =>
			{
				cpuClock += w == "cpuhog" ? 2.5 : 0.2;
				return 1;
			}, null, 1, null, () => 0, () => TimeSpan.FromSeconds(cpuClock), 20);

			ParserShapeTests.Check("engine words cpu: budget mode is cpu", outcome.BudgetMode == "cpu");
			ParserShapeTests.Check("engine words cpu: summary counts verified, skipped, and resource-limit",
				outcome.Summary == "1 verified, 1 skipped, 1 resource-limit");
			ParserShapeTests.Check("engine words cpu: records CPU time for non-skipped words only",
				outcome.WordCpuSeconds.ContainsKey("kita")
				&& outcome.WordCpuSeconds.ContainsKey("cpuhog")
				&& !outcome.WordCpuSeconds.ContainsKey("xqz")
				&& Math.Abs(outcome.WordCpuSeconds["kita"] - 0.2) < 1e-6
				&& Math.Abs(outcome.WordCpuSeconds["cpuhog"] - 2.5) < 1e-6);

			// Unexpected CPU overrun throws ParityMismatchException naming CPU budget.
			var unexpectedClock = 0.0;
			string failure = null;
			try
			{
				EngineWordCheck.Run(new List<(string, int)> { ("kita", 1), ("motu", 1), ("pase", 1) }, Outside, w =>
				{
					unexpectedClock += w == "motu" ? 2.0 : 0.1;
					return 1;
				}, 30, 1, null, () => 0, () => TimeSpan.FromSeconds(unexpectedClock), 20);
			}
			catch (ParityMismatchException ex)
			{
				failure = ex.Message;
			}
			ParserShapeTests.Check("engine words cpu: unexpected CPU overrun names word, CPU budget, and remaining words",
				failure != null && failure.Contains("\"motu\" not verified") && failure.Contains("exceeded 1 s CPU") && failure.Contains("motu, pase") && !failure.Contains("kita"));
		}

		private static void EngineOnlyEndToEnd()
		{
			var dir = FixtureDir();
			if (dir == null)
			{
				ParserShapeTests.Check("cpu e2e: fixture directory found", false);
				return;
			}
			var hcXml = Path.Combine(dir, "stem-name-restricted-root-allomorph.hc.xml");
			var expects = File.ReadAllLines(Path.Combine(dir, "expect.tsv")).Where(l => l.Length > 0)
				.SelectMany(l => new[] { "--expect", l.Split('\t')[0] + "=" + l.Split('\t')[1] }).ToArray();

			var (exit, stdout, stderr) = Capture(new[] { "verify-parity", "--engine-only", "--hc-xml", hcXml, "--word-cpu-seconds", "30" }.Concat(expects).ToArray());
			ParserShapeTests.Check("cpu e2e: --word-cpu-seconds 30 verifies (exit 0)" + (exit == 0 ? "" : " stderr: " + stderr), exit == 0);
			if (exit == 0)
			{
				var report = JObject.Parse(stdout);
				var cpuMap = (JObject)report["engineWordCpuSeconds"];
				ParserShapeTests.Check("cpu e2e: report records engineBudgetMode=cpu", (string)report["engineBudgetMode"] == "cpu");
				ParserShapeTests.Check("cpu e2e: report records non-negative per-word CPU seconds",
					cpuMap != null && cpuMap.Count > 0 && cpuMap.Properties().All(p => (double)p.Value >= 0.0));
			}

			(exit, stdout, stderr) = Capture(new[] { "verify-parity", "--engine-only", "--hc-xml", hcXml, "--word-cpu-seconds", "30", "--word-timeout-seconds", "60" }.Concat(expects).ToArray());
			ParserShapeTests.Check("cpu e2e: both flags report engineBudgetMode=cpu+wall",
				exit == 0 && (string)JObject.Parse(stdout)["engineBudgetMode"] == "cpu+wall");

			(exit, stdout, stderr) = Capture(new[] { "verify-parity", "--engine-only", "--hc-xml", hcXml }.Concat(expects).ToArray());
			ParserShapeTests.Check("cpu e2e: no budget flags report engineBudgetMode=none",
				exit == 0 && (string)JObject.Parse(stdout)["engineBudgetMode"] == "none");

			(exit, _, stderr) = Capture(new[] { "verify-parity", "--engine-only", "--hc-xml", hcXml, "--word-cpu-seconds", "0", "--expect", "tam=1" });
			ParserShapeTests.Check("cpu e2e: --word-cpu-seconds 0 exits 2",
				exit == ExitCodes.Usage && stderr.Contains("--word-cpu-seconds"));
		}

		private static (bool Ok, string Err) Parse(string[] args, out List<(string Word, int Count)> expectations,
			out int? wall, out int? cpu, out int? mem)
		{
			var oldErr = Console.Error;
			var errWriter = new StringWriter();
			Console.SetError(errWriter);
			try
			{
				var ok = EngineParity.TryParseOptions(args, "verify-parity", out expectations, out wall, out cpu, out mem);
				return (ok, errWriter.ToString());
			}
			finally
			{
				Console.SetError(oldErr);
			}
		}

		private static (int Exit, string Out, string Err) Capture(string[] args)
		{
			var oldOut = Console.Out;
			var oldErr = Console.Error;
			var outWriter = new StringWriter();
			var errWriter = new StringWriter();
			Console.SetOut(outWriter);
			Console.SetError(errWriter);
			try
			{
				return (EngineParity.RunEngineOnly(args), outWriter.ToString(), errWriter.ToString());
			}
			finally
			{
				Console.SetOut(oldOut);
				Console.SetError(oldErr);
			}
		}

		private static string FixtureDir()
		{
			var repo = AppContext.BaseDirectory;
			while (repo != null && !Directory.Exists(Path.Combine(repo, "tools", "xample-projector", "testdata")))
				repo = Path.GetDirectoryName(repo);
			return repo == null ? null : Path.Combine(repo, "tools", "xample-projector", "testdata", "engine-only-witness");
		}
	}
}
