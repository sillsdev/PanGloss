using System.IO;

namespace XampleProjector
{
	/// <summary>
	/// The files XAMPLE reads from the FieldWorks directory rather than from the project. Touches no FieldWorks type, so the
	/// portable parser-tests project compiles it.
	/// </summary>
	internal static class XampleSupportFiles
	{
		/// <summary>The fixed-files directory handed to LoadFiles as its first argument (XAmpleParser.cs:145 passes Configuration\Grammar of the data dir).</summary>
		internal static string FixedFilesDir(string fieldWorksDir) => Path.Combine(fieldWorksDir, "Language Explorer", "Configuration", "Grammar");

		/// <summary>
		/// The only fixed file LoadFiles reads is cd.tab, the character table (XAmpleDLLWrapper.cs:333 builds its path from the
		/// fixed-files directory); adctl.txt, gram.txt and lex.txt are the project's own. Null when it is present, else the
		/// refusal text: the file, and the fix for a FieldWorks dev build, whose Output\Debug lacks DistFiles' Language Explorer.
		/// </summary>
		internal static string MissingFileMessage(string fieldWorksDir)
		{
			var cdTable = Path.Combine(FixedFilesDir(fieldWorksDir), "cd.tab");
			if (File.Exists(cdTable))
				return null;
			return "missing XAMPLE file: " + cdTable + ". A FieldWorks dev build needs DistFiles\\Language Explorer copied into the FieldWorks output directory (" + fieldWorksDir
				+ "), so that Language Explorer\\Configuration\\Grammar\\cd.tab exists under it.";
		}
	}
}
