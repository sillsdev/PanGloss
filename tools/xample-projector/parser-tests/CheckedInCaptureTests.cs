using System;
using System.IO;
using System.Linq;
using Newtonsoft.Json.Linq;

namespace XampleProjector
{
	/// <summary>Runs --validate-capture over every checked-in capture, so one cannot drift from the schema or the pin sets.</summary>
	internal static class CheckedInCaptureTests
	{
		private static readonly string[] CaptureModes = { "project", "parse", "parse-hc", "inspect", "author", "mutate", "configure-probe" };
		private static readonly string[] Roots =
		{
			"conformance-staging", Path.Combine("docs", "divergences", "evidence"), Path.Combine("tools", "xample-projector", "testdata"),
		};

		internal static void Run()
		{
			var repo = AppContext.BaseDirectory;
			while (repo != null && !Directory.Exists(Path.Combine(repo, "tools", "xample-projector", "testdata")))
				repo = Path.GetDirectoryName(repo);
			ParserShapeTests.Check("captures: repository root found from the test binary", repo != null);
			if (repo == null) return;

			var checkedCount = 0;
			foreach (var root in Roots)
			{
				var dir = Path.Combine(repo, root);
				if (!Directory.Exists(dir)) continue;
				foreach (var path in Directory.EnumerateFiles(dir, "*.json", SearchOption.AllDirectories).OrderBy(p => p, StringComparer.Ordinal))
				{
					JObject document;
					try { document = JObject.Parse(File.ReadAllText(path)); }
					catch (Exception) { continue; }
					if (!CaptureModes.Contains((string)document["mode"])) continue;
					checkedCount++;
					var relative = Path.GetRelativePath(repo, path);
					var code = ValidateCapture.Run(path);
					ParserShapeTests.Check("captures: " + relative + " validates", code == ExitCodes.Ok);
				}
			}
			ParserShapeTests.Check("captures: at least one checked-in capture was found", checkedCount > 0);
			Console.WriteLine($"captures: validated {checkedCount} checked-in captures");
		}
	}
}
