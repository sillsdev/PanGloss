using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;

namespace XampleProjector
{
	/// <summary>
	/// One named FieldWorks build this tool is verified against: the file versions it pins, and
	/// which native XAmple DLL file that build ships. This file touches no FieldWorks type so the
	/// portable parser-tests project compiles it.
	/// </summary>
	internal sealed class PinSet
	{
		/// <summary>The loaded native module is always named this: it is what XAmpleManagedWrapper loads.</summary>
		internal const string LoadedXampleModuleName = "xample.dll";

		internal const string EnvVar = "PANGLOSS_FIELDWORKS_PINS";
		internal const string DefaultName = "9.3.10";

		internal string Name { get; }
		/// <summary>File name under the FieldWorks directory to file version, XAmple DLL included.</summary>
		internal IReadOnlyDictionary<string, string> Files { get; }
		/// <summary>Which key of <see cref="Files"/> is the native XAmple DLL (xample64.dll or xample.dll).</summary>
		internal string XampleDllName { get; }

		private PinSet(string name, string xampleDllName, params string[] fileVersionPairs)
		{
			Name = name;
			XampleDllName = xampleDllName;
			var files = new Dictionary<string, string>();
			for (var i = 0; i < fileVersionPairs.Length; i += 2)
				files[fileVersionPairs[i]] = fileVersionPairs[i + 1];
			if (!files.ContainsKey(xampleDllName))
				throw new InvalidOperationException("pin set " + name + " does not pin its XAmple DLL " + xampleDllName);
			Files = files;
		}

		internal string XampleVersion => Files[XampleDllName];

		/// <summary>The single table of named sets. Every pin check reads the selected entry.</summary>
		internal static readonly IReadOnlyList<PinSet> All = new[]
		{
			new PinSet("9.3.10", "xample64.dll",
				"ParserCore.dll", "9.3.10.1452",
				"SIL.LCModel.dll", "11.0.0.55173",
				"SIL.Machine.dll", "3.8.2.0",
				"SIL.Machine.Morphology.HermitCrab.dll", "3.8.2.0",
				"XAmpleManagedWrapper.dll", "9.3.10.1452",
				"xample64.dll", "3.12.23.21"),
			new PinSet("9.3.13", "xample.dll",
				"ParserCore.dll", "9.3.13.46366",
				"SIL.LCModel.dll", "11.0.0.55180",
				"SIL.Machine.dll", "3.9.6.0",
				"SIL.Machine.Morphology.HermitCrab.dll", "3.9.6.0",
				"XAmpleManagedWrapper.dll", "9.3.13.46366",
				"xample.dll", "3.12.23.21"),
		};

		/// <summary>Looks a set up by name; an unknown or empty name throws, listing the valid names.</summary>
		internal static PinSet Resolve(string name)
		{
			var found = All.FirstOrDefault(s => s.Name == name);
			if (found == null)
				throw new ArgumentException(string.Format("unknown FieldWorks pin set \"{0}\" (from {1}); valid names: {2}",
					name, EnvVar, string.Join(", ", All.Select(s => s.Name))));
			return found;
		}

		/// <summary>The set named by <see cref="EnvVar"/>, or <see cref="DefaultName"/> when the variable is unset. An empty value is an error, not the default.</summary>
		internal static PinSet FromEnvironment(string envValue) => Resolve(envValue ?? DefaultName);

		/// <summary>
		/// The set a capture was recorded under. A capture without "pinSet" predates the field and
		/// is a <see cref="DefaultName"/> capture: the only defaulting here, and it goes away when
		/// the checked-in captures are regenerated. A recorded name that is not a set throws.
		/// </summary>
		internal static PinSet ForCapture(string recordedPinSet) => Resolve(recordedPinSet ?? DefaultName);

		/// <summary>
		/// What is wrong with a capture's pin-set record, judged against the set it records and not the selected one
		/// (a 9.3.10 capture stays valid under 9.3.13). Every mode records it, so every mode is checked: an unknown
		/// "pinSet" fails; a recorded "xampleDll" must be that set's DLL; and when the capture carries "assemblyVersions"
		/// its keys must be exactly the set's files. A capture with no "pinSet" is a <see cref="DefaultName"/> capture.
		/// </summary>
		internal static IReadOnlyList<string> CaptureProblems(string recordedPinSet, string recordedXampleDll, IReadOnlyCollection<string> assemblyVersionKeys)
		{
			var problems = new List<string>();
			PinSet set;
			try { set = ForCapture(recordedPinSet); }
			catch (ArgumentException ex)
			{
				problems.Add(ex.Message);
				return problems;
			}
			if (recordedXampleDll != null && recordedXampleDll != set.XampleDllName)
				problems.Add(string.Format("\"xampleDll\" is {0} but pin set {1} pins {2}", recordedXampleDll, set.Name, set.XampleDllName));
			if (assemblyVersionKeys != null)
			{
				foreach (var missing in set.Files.Keys.Except(assemblyVersionKeys))
					problems.Add(string.Format("\"assemblyVersions\" is missing key \"{0}\" pinned by set {1}", missing, set.Name));
				foreach (var extra in assemblyVersionKeys.Except(set.Files.Keys))
					problems.Add(string.Format("\"assemblyVersions\" has key \"{0}\" not pinned by set {1}", extra, set.Name));
			}
			return problems;
		}

		/// <summary>
		/// Checks the native module loaded into the process against this set: it must be the
		/// FieldWorks directory's own xample.dll, at the pinned version, byte for byte equal to the
		/// pinned XAmple DLL file. Returns the problem, or null when it matches.
		/// </summary>
		internal string XampleModuleProblem(string fieldWorksDir, string loadedFileName, string loadedVersion)
		{
			var expectedPath = Path.GetFullPath(Path.Combine(fieldWorksDir, LoadedXampleModuleName));
			if (!string.Equals(expectedPath, loadedFileName, StringComparison.OrdinalIgnoreCase) || loadedVersion != XampleVersion)
				return "XAMPLE loaded an unpinned native module: " + loadedFileName;
			var pinnedPath = Path.Combine(fieldWorksDir, XampleDllName);
			if (!File.Exists(pinnedPath))
				return "pinned XAmple DLL " + XampleDllName + " is missing from " + fieldWorksDir;
			if (Sha256.OfFile(loadedFileName) != Sha256.OfFile(pinnedPath))
				return "loaded " + LoadedXampleModuleName + " differs from pinned " + XampleDllName;
			return null;
		}
	}
}
