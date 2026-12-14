using System;
using System.IO;
using System.Linq;
using System.Xml.Linq;
using Newtonsoft.Json.Linq;

namespace XampleProjector
{
	/// <summary>
	/// #1234: <c>verify-parity --engine-only</c> certifies a witness the author GrammarParser refuses. The fixture is flexicon's
	/// stem-name-restricted-root-allomorph (fpc edge-cases/, MIT): its grammar.xml carries HeadFeatures and StemNames, and its
	/// projected HC XML runs in the real Machine 3.8.2. Forms are invented.
	/// </summary>
	internal static class EngineOnlyVerifyTests
	{
		internal static void Run()
		{
			var dir = FixtureDir();
			ParserShapeTests.Check("engine-only: fixture directory found", dir != null);
			if (dir == null) return;
			var grammarPath = Path.Combine(dir, "grammar.xml");
			var hcXml = Path.Combine(dir, "stem-name-restricted-root-allomorph.hc.xml");
			var expects = File.ReadAllLines(Path.Combine(dir, "expect.tsv")).Where(l => l.Length > 0)
				.SelectMany(l => new[] { "--expect", l.Split('\t')[0] + "=" + l.Split('\t')[1] }).ToArray();

			// The author parser (what plain verify-parity runs first) refuses this grammar.
			var refusal = ParserShapeTests.Refuse("engine-only: the author GrammarParser refuses the flexicon witness", File.ReadAllText(grammarPath));
			ParserShapeTests.Check("engine-only: the refusal names HeadFeatures or StemNames", refusal.Contains("HeadFeatures") || refusal.Contains("StemName"));

			// The new mode needs neither grammar.xml nor a guid map, and the engine reproduces every expected count.
			var (exit, stdout, stderr) = Capture(new[] { "verify-parity", "--engine-only", "--hc-xml", hcXml }.Concat(expects).ToArray());
			ParserShapeTests.Check("engine-only: the witness verifies (exit 0)" + (exit == 0 ? "" : " stderr: " + stderr), exit == 0);
			if (exit == 0)
			{
				var report = JObject.Parse(stdout);
				ParserShapeTests.Check("engine-only: report names its mode", (string)report["mode"] == "verify-parity-engine-only");
				ParserShapeTests.Check("engine-only: every expected word was counted", ((JObject)report["engineAnalysisCounts"]).Count == expects.Length / 2);
				ParserShapeTests.Check("engine-only: no structural keys in the report", report["segmentCount"] == null && report["guidMapVerifiedCount"] == null);
			}

			// A wrong count still fails loudly with the parity exit.
			var wrong = expects.ToArray();
			wrong[1] = "tam=7";
			var (wrongExit, _, wrongErr) = Capture(new[] { "verify-parity", "--engine-only", "--hc-xml", hcXml }.Concat(wrong).ToArray());
			ParserShapeTests.Check("engine-only: a wrong count exits 8", wrongExit == ExitCodes.ParityMismatch && wrongErr.Contains("expected 7 analyses for \"tam\""));

			// Structured refusals: the structural options, a missing file, a missing expectation.
			var (grammarExit, _, grammarErr) = Capture(new[] { "verify-parity", "--engine-only", "--hc-xml", hcXml, "--grammar", grammarPath, "--expect", "tam=1" });
			ParserShapeTests.Check("engine-only: --grammar is refused, not ignored", grammarExit == ExitCodes.Usage && grammarErr.Contains("--grammar is not accepted"));
			var (guidExit, _, guidErr) = Capture(new[] { "verify-parity", "--engine-only", "--hc-xml", hcXml, "--guid-map", "x.json", "--expect", "tam=1" });
			ParserShapeTests.Check("engine-only: --guid-map is refused, not ignored", guidExit == ExitCodes.Usage && guidErr.Contains("--guid-map is not accepted"));
			var (missingExit, _, missingErr) = Capture(new[] { "verify-parity", "--engine-only", "--hc-xml", Path.Combine(dir, "absent.hc.xml"), "--expect", "tam=1" });
			ParserShapeTests.Check("engine-only: a missing --hc-xml exits 2", missingExit == ExitCodes.Usage && missingErr.Contains("does not exist"));
			var (noHcExit, _, noHcErr) = Capture(new[] { "verify-parity", "--engine-only", "--expect", "tam=1" });
			ParserShapeTests.Check("engine-only: no --hc-xml exits 2", noHcExit == ExitCodes.Usage && noHcErr.Contains("--hc-xml"));
			var (noExpectExit, _, noExpectErr) = Capture(new[] { "verify-parity", "--engine-only", "--hc-xml", hcXml });
			ParserShapeTests.Check("engine-only: zero --expect exits 2", noExpectExit == ExitCodes.Usage && noExpectErr.Contains("at least one --expect"));
			var badXml = Path.Combine(Path.GetTempPath(), "engine-only-bad-" + Guid.NewGuid().ToString("N") + ".hc.xml");
			File.WriteAllText(badXml, "<not-hc-xml");
			try
			{
				var (badExit, _, badErr) = Capture(new[] { "verify-parity", "--engine-only", "--hc-xml", badXml, "--expect", "tam=1" });
				ParserShapeTests.Check("engine-only: an HC XML that does not load exits 8 with a structured message", badExit == ExitCodes.ParityMismatch && badErr.Contains("does not load"));
			}
			finally
			{
				File.Delete(badXml);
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
