using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Xml;
using Newtonsoft.Json.Linq;
using SIL.Machine.Morphology.HermitCrab;

namespace XampleProjector
{
	/// <summary>
	/// The HC-engine half of verify-parity: load a projected HC XML into Machine and count each expected word's analyses.
	/// It touches no LibLCM type, so it runs in parser-tests on Linux. Two callers: the full verify-parity (after its
	/// structural checks) and <c>verify-parity --engine-only</c>, which certifies a witness that did not come from
	/// <c>author</c> (a flexicon-authored project) and so has no grammar.xml in the author subset and no guid map.
	/// </summary>
	internal static class EngineParity
	{
		internal const string Flag = "--engine-only";

		/// <summary>Reads every <c>--expect</c> and the budget options, writing the refusal (prefixed with the command name) itself; false means exit Usage.</summary>
		internal static bool TryParseOptions(string[] args, string command, out List<(string Word, int Count)> expectations,
			out int? wordTimeoutSeconds, out int? wordCpuSeconds, out int? maxMemoryMb)
		{
			expectations = new List<(string Word, int Count)>();
			wordTimeoutSeconds = null;
			wordCpuSeconds = null;
			maxMemoryMb = null;
			// The HC-engine check has nothing to check without at least one expectation --
			// silently running it with zero words would look like a pass while proving nothing.
			foreach (var raw in ArgParser.GetOptions(args, "--expect"))
			{
				var eq = raw.IndexOf('=');
				var count = 0;
				if (eq <= 0 || eq == raw.Length - 1 || !(raw.Substring(eq + 1) == EngineWordCheck.SkippedCount || raw.Substring(eq + 1) == EngineWordCheck.ResourceLimitCount || raw.Substring(eq + 1) == EngineWordCheck.InfiniteLoopCount || (int.TryParse(raw.Substring(eq + 1), out count) && count >= 0)))
				{
					Console.Error.WriteLine("{0}: --expect \"{1}\" is not shaped WORD=COUNT (not negative), WORD=skip, WORD=resource-limit or WORD=infinite-loop.", command, raw);
					return false;
				}
				expectations.Add((raw.Substring(0, eq),
					raw.Substring(eq + 1) == EngineWordCheck.SkippedCount ? EngineWordCheck.SkippedExpected : raw.Substring(eq + 1) == EngineWordCheck.ResourceLimitCount ? EngineWordCheck.ResourceLimitExpected : raw.Substring(eq + 1) == EngineWordCheck.InfiniteLoopCount ? EngineWordCheck.InfiniteLoopMarker : count));
			}
			if (!TryGetPositiveInt(args, "--word-timeout-seconds", command, out wordTimeoutSeconds) ||
				!TryGetPositiveInt(args, "--word-cpu-seconds", command, out wordCpuSeconds) ||
				!TryGetPositiveInt(args, "--max-memory-mb", command, out maxMemoryMb))
				return false;
			if (expectations.Any(e => e.Count == EngineWordCheck.ResourceLimitExpected) && wordTimeoutSeconds == null && wordCpuSeconds == null && maxMemoryMb == null)
			{
				Console.Error.WriteLine("{0}: --expect WORD=resource-limit needs --word-timeout-seconds, --word-cpu-seconds, or --max-memory-mb (without a limit the word could never hit one).", command);
				return false;
			}
			if (expectations.Count == 0)
			{
				Console.Error.WriteLine("{0}: at least one --expect WORD=COUNT is required (the HC-engine check has no oracle-independent way to know a correct analysis count).", command);
				return false;
			}
			return true;
		}

		/// <summary>An absent option is "no limit"; a present one must be a positive whole number.</summary>
		private static bool TryGetPositiveInt(string[] args, string name, string command, out int? value)
		{
			value = null;
			if (!ArgParser.TryGetOption(args, name, out var text))
				return true;
			if (int.TryParse(text, out var parsed) && parsed > 0)
			{
				value = parsed;
				return true;
			}
			Console.Error.WriteLine("{0}: {1} \"{2}\" is not a positive whole number.", command, name, text);
			return false;
		}

		/// <summary>
		/// <c>verify-parity --engine-only --hc-xml &lt;x.hc.xml&gt; --expect WORD=COUNT ...</c>: the HC-engine check alone. It never reads
		/// grammar.xml, re-derives the structure, or opens the authored project, so it takes none of <c>--grammar</c>, <c>--guid-map</c>.
		/// Those two are refused (exit 2) rather than ignored: a caller who passes them expects the structural proof they select.
		/// </summary>
		internal static int RunEngineOnly(string[] args)
		{
			const string command = "verify-parity --engine-only";
			foreach (var structural in new[] { "--grammar", "--guid-map" })
			{
				if (ArgParser.TryGetOption(args, structural, out _))
				{
					Console.Error.WriteLine("{0}: {1} is not accepted: this mode checks only the HC-engine analysis counts and skips the grammar.xml structure and the guid map. Drop {1}, or drop --engine-only for the full structural proof.", command, structural);
					return ExitCodes.Usage;
				}
			}
			if (!ArgParser.TryGetOption(args, "--hc-xml", out var hcXmlPath))
			{
				Console.Error.WriteLine("{0}: --hc-xml <projected.hc.xml> is required.", command);
				return ExitCodes.Usage;
			}
			if (!TryParseOptions(args, command, out var expectations, out var wordTimeoutSeconds, out var wordCpuSeconds, out var maxMemoryMb))
				return ExitCodes.Usage;
			if (!File.Exists(hcXmlPath))
			{
				Console.Error.WriteLine("{0}: --hc-xml \"{1}\" does not exist.", command, hcXmlPath);
				return ExitCodes.Usage;
			}

			var report = new JObject();
			try
			{
				Check(hcXmlPath, expectations, wordTimeoutSeconds, wordCpuSeconds, maxMemoryMb, report);
			}
			catch (ParityMismatchException ex)
			{
				Console.Error.WriteLine("Parity mismatch: {0}", ex.Message);
				return ExitCodes.ParityMismatch;
			}
			catch (Exception ex) when (ex is XmlException || ex is InvalidOperationException)
			{
				Console.Error.WriteLine("Parity mismatch: --hc-xml \"{0}\" does not load into the HC engine: {1}", hcXmlPath, ex.Message);
				return ExitCodes.ParityMismatch;
			}
			report[Fields.SchemaVersion] = SchemaVersion.Current;
			report["mode"] = "verify-parity-engine-only";
			Console.WriteLine(report.ToString(Newtonsoft.Json.Formatting.Indented));
			return ExitCodes.Ok;
		}

		internal static void Check(string hcXmlPath, IReadOnlyList<(string Word, int Count)> expectations,
			int? wordTimeoutSeconds, int? wordCpuSeconds, int? maxMemoryMb, JObject report)
		{
			var language = XmlLanguageLoader.Load(hcXmlPath);
			// Never assign any Morpher property beyond the constructor -- every expected.tsv in
			// conformance was generated the same way (conformance/PROTOCOL.md section 8).
			var morpher = new Morpher(new TraceManager(), language);
			// Only the segmenting step ParseWord starts with (Morpher.ParseWord) may throw InvalidShapeException; a throw from anywhere else fails the run.
			bool OutsideTable(string word)
			{
				try
				{
					language.SurfaceStratum.CharacterDefinitionTable.Segment(word);
					return false;
				}
				catch (InvalidShapeException)
				{
					return true;
				}
			}
			// Machine throws InfiniteLoopException when an epenthesis rule feeds itself (EpenthesisSynthesisRewriteSubruleSpec.cs:33); ParseWord's
			// parallel search may wrap it in an AggregateException. Left uncaught on the worker it ends the process, so it is a per-word outcome.
			int ParseOrLoop(string word)
			{
				try
				{
					return morpher.ParseWord(word).Count();
				}
				catch (Exception ex) when (IsInfiniteLoop(ex))
				{
					return EngineWordCheck.InfiniteLoopMarker;
				}
			}
			var outcome = EngineWordCheck.Run(expectations, OutsideTable, ParseOrLoop, wordTimeoutSeconds, wordCpuSeconds, maxMemoryMb);
			var counts = new JObject();
			foreach (var word in outcome.Words)
			{
				if (int.TryParse(word.Value, out var count))
					counts[word.Key] = count;
				else
					counts[word.Key] = word.Value;
			}
			report["engineAnalysisCounts"] = counts;
			report["engineSummary"] = outcome.Summary;
			report["engineBudgetMode"] = outcome.BudgetMode;
			report["engineWordCpuSeconds"] = JObject.FromObject(outcome.WordCpuSeconds);
		}

		private static bool IsInfiniteLoop(Exception ex) => EngineWordCheck.IsOnly(ex, inner => inner is InfiniteLoopException);
	}
}
