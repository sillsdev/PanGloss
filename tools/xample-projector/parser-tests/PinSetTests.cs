using System;
using System.IO;
using System.Linq;

namespace XampleProjector
{
	/// <summary>Pin-set selection, the unknown-name refusal and the native XAmple DLL-name check. Touches no FieldWorks install: the DLL check runs on temp files.</summary>
	internal static class PinSetTests
	{
		internal static void Run()
		{
			ParserShapeTests.Check("pins: unset selects the 9.3.10 default", PinSet.FromEnvironment(null).Name == "9.3.10");
			var old = PinSet.Resolve("9.3.10");
			var next = PinSet.Resolve("9.3.13");
			ParserShapeTests.Check("pins: 9.3.10 pins xample64.dll", old.XampleDllName == "xample64.dll" && old.Files.ContainsKey("xample64.dll") && !old.Files.ContainsKey("xample.dll"));
			ParserShapeTests.Check("pins: 9.3.13 pins xample.dll, not xample64.dll", next.XampleDllName == "xample.dll" && next.Files.ContainsKey("xample.dll") && !next.Files.ContainsKey("xample64.dll"));
			ParserShapeTests.Check("pins: 9.3.13 selected by name", PinSet.FromEnvironment("9.3.13") == next);
			ParserShapeTests.Check("pins: 9.3.13 versions", next.Files["ParserCore.dll"] == "9.3.13.46366" && next.Files["XAmpleManagedWrapper.dll"] == "9.3.13.46366"
				&& next.Files["SIL.LCModel.dll"] == "11.0.0.55180" && next.Files["SIL.Machine.dll"] == "3.9.6.0"
				&& next.Files["SIL.Machine.Morphology.HermitCrab.dll"] == "3.9.6.0" && next.XampleVersion == "3.12.23.21");
			ParserShapeTests.Check("pins: both sets pin the same file names but for the XAmple DLL",
				old.Files.Keys.Where(k => k != old.XampleDllName).OrderBy(k => k).SequenceEqual(next.Files.Keys.Where(k => k != next.XampleDllName).OrderBy(k => k)));

			foreach (var bad in new[] { "9.3.11", "", "9.3.13 ", "latest" })
			{
				string message = null;
				try { PinSet.FromEnvironment(bad); }
				catch (ArgumentException ex) { message = ex.Message; }
				ParserShapeTests.Check("pins: unknown name \"" + bad + "\" is refused, naming the valid sets",
					message != null && message.Contains("9.3.10") && message.Contains("9.3.13") && message.Contains(PinSet.EnvVar));
			}

			ParserShapeTests.Check("pins: a capture without pinSet is a 9.3.10 capture", PinSet.ForCapture(null) == old);
			ParserShapeTests.Check("pins: a capture records its own set", PinSet.ForCapture("9.3.13") == next);
			var unknownRecorded = false;
			try { PinSet.ForCapture("9.3.99"); } catch (ArgumentException) { unknownRecorded = true; }
			ParserShapeTests.Check("pins: a capture recording an unknown set is refused", unknownRecorded);

			var keys9310 = old.Files.Keys.ToList();
			ParserShapeTests.Check("capture: no pinSet, 9.3.10 keys is valid", PinSet.CaptureProblems(null, null, keys9310).Count == 0);
			ParserShapeTests.Check("capture: no pinSet, 9.3.13 keys is refused", PinSet.CaptureProblems(null, null, next.Files.Keys.ToList()).Count > 0);
			ParserShapeTests.Check("capture: 9.3.13 recorded with its own keys and DLL is valid", PinSet.CaptureProblems("9.3.13", "xample.dll", next.Files.Keys.ToList()).Count == 0);
			var wrongDll = PinSet.CaptureProblems("9.3.13", "xample64.dll", next.Files.Keys.ToList());
			ParserShapeTests.Check("capture: recorded xampleDll that is not the set's is refused naming both", wrongDll.Count == 1 && wrongDll[0].Contains("xample64.dll") && wrongDll[0].Contains("xample.dll"));
			ParserShapeTests.Check("capture: a parse/parse-hc capture (no assemblyVersions) with an unknown pinSet is refused", PinSet.CaptureProblems("9.3.99", null, null).Count == 1);
			ParserShapeTests.Check("capture: a parse/parse-hc capture (no assemblyVersions) with a known pinSet is valid", PinSet.CaptureProblems("9.3.13", null, null).Count == 0);
			ParserShapeTests.Check("capture: missing-key message names the set", PinSet.CaptureProblems("9.3.13", null, keys9310).Any(m => m.Contains("9.3.13")));

			var fw = Path.Combine(Path.GetTempPath(), "xsf-tests-" + Guid.NewGuid().ToString("N"));
			Directory.CreateDirectory(fw);
			try
			{
				var message = XampleSupportFiles.MissingFileMessage(fw);
				ParserShapeTests.Check("support files: a missing cd.tab is named with the DistFiles fix hint",
					message != null && message.Contains("cd.tab") && message.Contains("DistFiles\\Language Explorer") && message.Contains(fw));
				Directory.CreateDirectory(XampleSupportFiles.FixedFilesDir(fw));
				File.WriteAllText(Path.Combine(XampleSupportFiles.FixedFilesDir(fw), "cd.tab"), "x");
				ParserShapeTests.Check("support files: cd.tab present is accepted", XampleSupportFiles.MissingFileMessage(fw) == null);
			}
			finally
			{
				Directory.Delete(fw, recursive: true);
			}

			var root = Path.Combine(Path.GetTempPath(), "pinset-tests-" + Guid.NewGuid().ToString("N"));
			Directory.CreateDirectory(root);
			try
			{
				var loaded = Path.GetFullPath(Path.Combine(root, "xample.dll"));
				File.WriteAllBytes(loaded, new byte[] { 1, 2, 3 });
				// 9.3.13: the pinned file IS xample.dll, so no second file is needed.
				ParserShapeTests.Check("xample: 9.3.13 accepts the loaded xample.dll at the pinned version", next.XampleModuleProblem(root, loaded, "3.12.23.21") == null);
				ParserShapeTests.Check("xample: wrong version refused", next.XampleModuleProblem(root, loaded, "3.12.23.20") != null);
				ParserShapeTests.Check("xample: module outside the pinned directory refused", next.XampleModuleProblem(Path.Combine(root, "other"), loaded, "3.12.23.21") != null);

				// 9.3.10: the loaded xample.dll must match xample64.dll byte for byte.
				ParserShapeTests.Check("xample: 9.3.10 refuses when xample64.dll is missing", old.XampleModuleProblem(root, loaded, "3.12.23.21") != null);
				File.WriteAllBytes(Path.Combine(root, "xample64.dll"), new byte[] { 9 });
				ParserShapeTests.Check("xample: 9.3.10 refuses a loaded xample.dll that differs from xample64.dll", old.XampleModuleProblem(root, loaded, "3.12.23.21") != null);
				File.WriteAllBytes(Path.Combine(root, "xample64.dll"), new byte[] { 1, 2, 3 });
				ParserShapeTests.Check("xample: 9.3.10 accepts an identical xample64.dll", old.XampleModuleProblem(root, loaded, "3.12.23.21") == null);
				File.Delete(Path.Combine(root, "xample64.dll"));
				ParserShapeTests.Check("xample: 9.3.13 does not look for xample64.dll", next.XampleModuleProblem(root, loaded, "3.12.23.21") == null);
			}
			finally
			{
				Directory.Delete(root, recursive: true);
			}
		}
	}
}
