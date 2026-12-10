using System;
using System.Collections.Generic;
using System.IO;
using System.Linq;
using System.Text.RegularExpressions;
using System.Xml;
using System.Xml.Linq;
using Newtonsoft.Json.Linq;
using SIL.LCModel;
using SIL.Machine.Morphology.HermitCrab;

namespace XampleProjector
{
	/// <summary>
	/// Structural + HC-engine proof that `project` on an authored project reproduces the fixture
	/// it was authored from. Reusable as a plain subcommand (no LCM/FieldWorks project touched --
	/// only the produced HC XML and the sibling XAMPLE files `project` wrote alongside it), so it
	/// can be driven from Rust later without going through `author` at all. Every structural
	/// expectation (rule/lex-entry shapes, the character table) is derived from the re-parsed
	/// grammar.xml itself, never hardcoded to one fixture; the HC-engine analysis counts are the
	/// one thing this command cannot derive (only an oracle knows the correct count for a word),
	/// so the caller supplies them via repeated <c>--expect WORD=COUNT</c>.
	/// </summary>
	internal static class VerifyParityCommand
	{
		internal static int Run(string[] args, string fieldWorksDir)
		{
			if (!ArgParser.TryGetOption(args, "--grammar", out var grammarPath) ||
				!ArgParser.TryGetOption(args, "--hc-xml", out var hcXmlPath) ||
				!ArgParser.TryGetOption(args, "--guid-map", out var guidMapPath))
			{
				Program.WriteUsage();
				return ExitCodes.Usage;
			}

			// The HC-engine check has nothing to check without at least one expectation --
			// silently running it with zero words would look like a pass while proving nothing.
			var expectations = new List<(string Word, int Count)>();
			foreach (var raw in ArgParser.GetOptions(args, "--expect"))
			{
				var eq = raw.IndexOf('=');
				var count = 0;
				if (eq <= 0 || eq == raw.Length - 1 || !(raw.Substring(eq + 1) == EngineWordCheck.SkippedCount || raw.Substring(eq + 1) == EngineWordCheck.ResourceLimitCount || raw.Substring(eq + 1) == EngineWordCheck.InfiniteLoopCount || (int.TryParse(raw.Substring(eq + 1), out count) && count >= 0)))
				{
					Console.Error.WriteLine("verify-parity: --expect \"{0}\" is not shaped WORD=COUNT (not negative), WORD=skip, WORD=resource-limit or WORD=infinite-loop.", raw);
					return ExitCodes.Usage;
				}
				expectations.Add((raw.Substring(0, eq),
					raw.Substring(eq + 1) == EngineWordCheck.SkippedCount ? EngineWordCheck.SkippedExpected : raw.Substring(eq + 1) == EngineWordCheck.ResourceLimitCount ? EngineWordCheck.ResourceLimitExpected : raw.Substring(eq + 1) == EngineWordCheck.InfiniteLoopCount ? EngineWordCheck.InfiniteLoopMarker : count));
			}
			if (!TryGetPositiveInt(args, "--word-timeout-seconds", out var wordTimeoutSeconds) || !TryGetPositiveInt(args, "--max-memory-mb", out var maxMemoryMb))
				return ExitCodes.Usage;
			if (expectations.Any(e => e.Count == EngineWordCheck.ResourceLimitExpected) && wordTimeoutSeconds == null && maxMemoryMb == null)
			{
				Console.Error.WriteLine("verify-parity: --expect WORD=resource-limit needs --word-timeout-seconds or --max-memory-mb (without a limit the word could never hit one).");
				return ExitCodes.Usage;
			}
			if (expectations.Count == 0)
			{
				Console.Error.WriteLine("verify-parity: at least one --expect WORD=COUNT is required (the HC-engine check has no oracle-independent way to know a correct analysis count).");
				Program.WriteUsage();
				return ExitCodes.Usage;
			}

			GrammarModel grammar;
			var fixtureDoc = LoadXml(grammarPath);
			try
			{
				grammar = GrammarParser.Parse(fixtureDoc, GuessingMarker.ForGrammar(grammarPath));
			}
			catch (GrammarAuthorException ex)
			{
				Console.Error.WriteLine("Parity mismatch: grammar.xml no longer parses under the supported subset: {0}", ex.Message);
				return ExitCodes.ParityMismatch;
			}

			var guidMapDoc = JObject.Parse(File.ReadAllText(guidMapPath));
			Dictionary<string, Guid> guidMap;
			try
			{
				guidMap = ((JObject)guidMapDoc[Fields.GuidMap]).Properties()
					.ToDictionary(p => p.Name, p => Guid.Parse((string)p.Value));
			}
			catch (Exception ex) when (ex is FormatException || ex is NullReferenceException)
			{
				Console.Error.WriteLine("Parity mismatch: --guid-map \"{0}\" has no valid \"{1}\" object: {2}", guidMapPath, Fields.GuidMap, ex.Message);
				return ExitCodes.ParityMismatch;
			}
			var projectPathRelative = (string)guidMapDoc[Fields.ProjectPath];
			if (projectPathRelative == null)
			{
				Console.Error.WriteLine("Parity mismatch: --guid-map \"{0}\" has no \"{1}\"", guidMapPath, Fields.ProjectPath);
				return ExitCodes.ParityMismatch;
			}
			var projectPath = Path.Combine(Path.GetDirectoryName(Path.GetFullPath(guidMapPath)) ?? ".", projectPathRelative);

			var hcDoc = LoadXml(hcXmlPath);
			var report = new JObject();
			try
			{
				var structure = new Dictionary<string, object>();
				ParityStructure.CheckMorphologicalRules(hcDoc, grammar, structure);
				ParityStructure.CheckLexicalEntries(hcDoc, grammar, structure);
				ParityStructure.CheckStrata(hcDoc, grammar, structure);
				DerivationalRuleParity.Check(hcDoc, grammar, structure);
				ParityStructure.CheckPhonologicalRules(hcDoc, grammar, structure);
				ParityStructure.CheckPhonologicalRuleBodies(fixtureDoc, hcDoc, structure);
				CheckCharacterTable(hcDoc, grammar, report);
				ParityStructure.CheckSlotOrder(hcDoc, grammar, structure);
				foreach (var kv in structure)
					report[kv.Key] = JToken.FromObject(kv.Value);
				CheckXampleFiles(hcXmlPath, report);
				CheckHcEngine(hcXmlPath, expectations, wordTimeoutSeconds, maxMemoryMb, report);

				// The structural checks above read only grammar.xml and the HC-XML/XAMPLE files
				// `project` wrote; the guid map is only meaningful against the live authored
				// project, so it is the one check that has to open LCM.
				var lcmExit = FieldWorksSession.Run(fieldWorksDir, projectPath, (cache, logger) =>
				{
					CheckAuthoredProject(cache, grammar, guidMap, report);
					CheckXampleLexRecords(cache, report);
					return ExitCodes.Ok;
				});
				if (lcmExit != ExitCodes.Ok)
					return lcmExit;
			}
			catch (ParityMismatchException ex)
			{
				Console.Error.WriteLine("Parity mismatch: {0}", ex.Message);
				return ExitCodes.ParityMismatch;
			}

			report[Fields.SchemaVersion] = SchemaVersion.Current;
			report["mode"] = "verify-parity";
			Console.WriteLine(report.ToString(Newtonsoft.Json.Formatting.Indented));
			return ExitCodes.Ok;
		}

		private static XDocument LoadXml(string path)
		{
			var settings = new XmlReaderSettings { DtdProcessing = DtdProcessing.Ignore };
			using (var reader = XmlReader.Create(path, settings))
				return XDocument.Load(reader);
		}

		private static void CheckCharacterTable(XDocument hcDoc, GrammarModel grammar, JObject report)
		{
			var table = hcDoc.Root.Element("Language").Element("CharacterDefinitionTable");
			var reps = table.Element("SegmentDefinitions").Elements("SegmentDefinition")
				.SelectMany(sd => sd.Element("Representations").Elements("Representation"))
				.Select(r => (string)r)
				.Distinct()
				.OrderBy(s => s, StringComparer.Ordinal)
				.ToList();
			var expected = grammar.Phonemes.SelectMany(p => p.Representations).Distinct().OrderBy(s => s, StringComparer.Ordinal).ToList();
			if (!reps.SequenceEqual(expected))
				throw new ParityMismatchException($"expected character table {{{string.Join(",", expected)}}}, found {{{string.Join(",", reps)}}}");
			report["segmentCount"] = reps.Count;
		}


		private static void CheckXampleFiles(string hcXmlPath, JObject report)
		{
			var dir = Path.GetDirectoryName(Path.GetFullPath(hcXmlPath));
			var fileName = Path.GetFileName(hcXmlPath);
			if (!fileName.EndsWith(".hc.xml", StringComparison.Ordinal))
				throw new ParityMismatchException($"--hc-xml path \"{hcXmlPath}\" does not end in \".hc.xml\"");
			var database = fileName.Substring(0, fileName.Length - ".hc.xml".Length);

			var lexPath = Path.Combine(dir, database + "lex.txt");
			if (!File.Exists(lexPath))
				throw new ParityMismatchException($"expected XAMPLE lexicon file not found: {lexPath}");
			var lexText = File.ReadAllText(lexPath);
			// The \lx count is compared against the authored LexEntries in CheckXampleLexRecords (it needs the LCM project).
			report["xampleLexRecordCount"] = Regex.Matches(lexText, @"^\\lx ", RegexOptions.Multiline).Count;

			foreach (var suffix in new[] { "adctl.txt", "gram.txt" })
			{
				var path = Path.Combine(dir, database + suffix);
				if (!File.Exists(path) || new FileInfo(path).Length == 0)
					throw new ParityMismatchException($"expected non-empty XAMPLE file: {path}");
			}
		}

		private static void CheckXampleLexRecords(LcmCache cache, JObject report)
		{
			bool Has(ILexEntry entry, Guid morphType) => EntryForms(entry).Any(f => f.MorphTypeRA != null && f.MorphTypeRA.Guid == morphType);
			var shapes = cache.ServiceLocator.GetInstance<ILexEntryRepository>().AllInstances().Select(entry => new ParityStructure.LexEntryShape
			{
				MsaCount = entry.MorphoSyntaxAnalysesOC.Count,
				IsCircumfix = entry.LexemeFormOA != null && entry.LexemeFormOA.MorphTypeRA != null && entry.LexemeFormOA.MorphTypeRA.Guid == MoMorphTypeTags.kguidMorphCircumfix,
				HasPrefixForm = Has(entry, MoMorphTypeTags.kguidMorphPrefix),
				HasSuffixForm = Has(entry, MoMorphTypeTags.kguidMorphSuffix),
				HasInfixForm = Has(entry, MoMorphTypeTags.kguidMorphInfix),
				IsEnclitic = Has(entry, MoMorphTypeTags.kguidMorphEnclitic),
				TypedReferenceComponentMsaCounts = entry.EntryRefsOS
					.Where(r => r.VariantEntryTypesRS.Count + r.ComplexEntryTypesRS.Count > 0)
					.SelectMany(r => r.ComponentLexemesRS.OfType<ILexEntry>())
					.Select(component => component.MorphoSyntaxAnalysesOC.Count)
					.ToList(),
			}).ToList();
			var expected = ParityStructure.ExpectedXampleLexRecords(shapes);
			var found = (int)report["xampleLexRecordCount"];
			if (found != expected)
				throw new ParityMismatchException($"expected {expected} XAMPLE lex.txt entries (\\lx records, one per LexEntry and MSA plus circumfix suffix and enclitic root records), found {found}");
		}

		private static IEnumerable<IMoForm> EntryForms(ILexEntry entry)
		{
			if (entry.LexemeFormOA != null)
				yield return entry.LexemeFormOA;
			foreach (var form in entry.AlternateFormsOS)
				yield return form;
		}

		/// <summary>An absent option is "no limit"; a present one must be a positive whole number.</summary>
		private static bool TryGetPositiveInt(string[] args, string name, out int? value)
		{
			value = null;
			if (!ArgParser.TryGetOption(args, name, out var text))
				return true;
			if (int.TryParse(text, out var parsed) && parsed > 0)
			{
				value = parsed;
				return true;
			}
			Console.Error.WriteLine("verify-parity: {0} \"{1}\" is not a positive whole number.", name, text);
			return false;
		}

		private static void CheckHcEngine(string hcXmlPath, IReadOnlyList<(string Word, int Count)> expectations, int? wordTimeoutSeconds, int? maxMemoryMb, JObject report)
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
			var outcome = EngineWordCheck.Run(expectations, OutsideTable, ParseOrLoop, wordTimeoutSeconds, maxMemoryMb);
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
		}

		private static bool IsInfiniteLoop(Exception ex) => EngineWordCheck.IsOnly(ex, inner => inner is InfiniteLoopException);

		/// <summary>The authored feature struct holds exactly the fixture's (feature, symbol) pairs, mapped through guidMap.</summary>
		private static void CheckFeatureValues(string label, IFsFeatStruc authored, IReadOnlyList<FeatureValueModel> expected, Dictionary<string, Guid> guidMap)
		{
			var expectedPairs = expected.Select(v => (guidMap[v.FeatureId], guidMap[v.SymbolId])).OrderBy(p => p.Item1).ToList();
			var actualPairs = (authored == null ? Enumerable.Empty<IFsFeatureSpecification>() : authored.FeatureSpecsOC)
				.Select(spec => spec as IFsClosedValue)
				.Select(cv => (cv?.FeatureRA?.Guid ?? Guid.Empty, cv?.ValueRA?.Guid ?? Guid.Empty))
				.OrderBy(p => p.Item1).ToList();
			if (!actualPairs.SequenceEqual(expectedPairs))
				throw new ParityMismatchException($"{label}: authored feature values [{string.Join(",", actualPairs)}] do not match the fixture's (feature, symbol) guids [{string.Join(",", expectedPairs)}]");
		}

		/// <summary>
		/// The only check here that opens the authored LCM project rather than reading grammar.xml
		/// or the projected HC-XML/XAMPLE files: binds --guid-map to the live object graph so a
		/// swapped or emptied guid map is caught here, not silently accepted (see README).
		/// </summary>
		private static void CheckAuthoredProject(LcmCache cache, GrammarModel grammar, Dictionary<string, Guid> guidMap, JObject report)
		{
			var repo = cache.ServiceLocator.GetInstance<ICmObjectRepository>();

			ICmObject Resolve(string fixtureId, string expectedClassName)
			{
				if (!guidMap.TryGetValue(fixtureId, out var guid))
					throw new ParityMismatchException($"guidMap is missing fixture id \"{fixtureId}\" (expected a {expectedClassName})");
				if (!repo.TryGetObject(guid, out var obj))
					throw new ParityMismatchException($"guidMap[\"{fixtureId}\"] = {guid} does not resolve to any object in the authored project");
				if (obj.ClassName != expectedClassName)
					throw new ParityMismatchException($"guidMap[\"{fixtureId}\"] = {guid} resolves to a {obj.ClassName}, expected a {expectedClassName}");
				return obj;
			}

			// (a) every guidMap guid resolves to an object of the expected LCM class.
			foreach (var pos in grammar.PartsOfSpeech)
				Resolve(pos.Id, "PartOfSpeech");
			foreach (var feature in grammar.PhonologicalFeatures)
			{
				Resolve(feature.Id, "FsClosedFeature");
				foreach (var symbol in feature.Symbols)
					Resolve(symbol.Id, "FsSymFeatVal");
			}
			foreach (var phoneme in grammar.Phonemes)
			{
				var lcmPhoneme = (IPhPhoneme)Resolve(phoneme.Id, "PhPhoneme");
				CheckFeatureValues($"SegmentDefinition \"{phoneme.Id}\"", lcmPhoneme.FeaturesOA, phoneme.FeatureValues, guidMap);
			}
			foreach (var marker in grammar.BoundaryMarkers)
				Resolve(marker.Id, "PhBdryMarker");
			foreach (var nc in grammar.NaturalClasses)
				Resolve(nc.Id, "PhNCSegments");
			foreach (var nc in grammar.FeatureNaturalClasses)
			{
				var lcmClass = (IPhNCFeatures)Resolve(nc.Id, "PhNCFeatures");
				CheckFeatureValues($"FeatureNaturalClass \"{nc.Id}\"", lcmClass.FeaturesOA, nc.FeatureValues, guidMap);
			}
			foreach (var feature in grammar.MprFeatures)
				Resolve(feature.Id, "CmPossibility");
			foreach (var rule in grammar.PhonologicalRules)
				Resolve(rule.Id, rule.IsMetathesis ? "PhMetathesisRule" : "PhRegularRule");
			// HCLoader applies rules in PhonRulesOS order (HCLoader.cs:315), which author writes in the stratum's listed order.
			var expectedRuleOrder = grammar.PhonologicalRules.Select(r => guidMap[r.Id]).ToList();
			var actualRuleOrder = cache.LanguageProject.PhonologicalDataOA.PhonRulesOS.Select(r => r.Guid).ToList();
			if (!actualRuleOrder.SequenceEqual(expectedRuleOrder))
				throw new ParityMismatchException($"PhonRulesOS guid order [{string.Join(",", actualRuleOrder)}] does not match the fixture's phonological rules in listed order [{string.Join(",", expectedRuleOrder)}]");
			foreach (var rule in grammar.MorphologicalRules.Values)
			{
				Resolve(rule.Id, "LexEntry");
				// An enclitic is one FieldWorks entry of the enclitic morph type: HCLoader loads its form both as a clitic
				// rule and as a stem copy (HCLoader.cs:301, 305), and the entry's form is a stem-class allomorph, so the
				// clitic subrule id aliases that MoStemAllomorph (GrammarAuthor.CreateStemEntries); other subrules are affixes.
				foreach (var subrule in rule.Subrules)
					Resolve(subrule.Id, rule.IsClitic ? "MoStemAllomorph" : "MoAffixAllomorph");
			}
			foreach (var template in grammar.AffixTemplates)
			{
				Resolve(template.Name, "MoInflAffixTemplate");
				foreach (var slot in template.Slots)
					Resolve(slot.Name, "MoInflAffixSlot");
			}
			foreach (var lexEntry in grammar.LexicalEntries)
			{
				Resolve(lexEntry.Id, "LexEntry");
				foreach (var allo in lexEntry.Allomorphs)
					Resolve(allo.Id, "MoStemAllomorph");
			}
			for (var i = 0; i < grammar.MorphemeCoOccurrenceRules.Count; i++)
				Resolve($"morphemeCoOccurrence[{i}]", "MoMorphAdhocProhib");
			for (var i = 0; i < grammar.AllomorphCoOccurrenceRules.Count; i++)
				Resolve($"allomorphCoOccurrence[{i}]", "MoAlloAdhocProhib");

			// (b) the template's SuffixSlotsRS guid sequence equals the fixture's suffix slots in declaration order, and its
			// PrefixSlotsRS the fixture's prefix slots in reverse declaration order (HCLoader.cs:298 reverses it), mapped through guidMap.
			foreach (var template in grammar.AffixTemplates)
			{
				var lcmTemplate = (IMoInflAffixTemplate)Resolve(template.Name, "MoInflAffixTemplate");
				bool SlotIsPrefix(SlotModel slot) => slot.IsPrefix;

				var expectedPrefixOrder = template.Slots.Where(SlotIsPrefix).Select(s => guidMap[s.Name]).Reverse().ToList();
				var actualPrefixOrder = lcmTemplate.PrefixSlotsRS.Select(s => s.Guid).ToList();
				if (!actualPrefixOrder.SequenceEqual(expectedPrefixOrder))
				{
					throw new ParityMismatchException(
						$"AffixTemplate \"{template.Name}\": PrefixSlotsRS guid order [{string.Join(",", actualPrefixOrder)}] " +
						$"does not match the fixture's prefix slots in reverse declaration order mapped through guidMap [{string.Join(",", expectedPrefixOrder)}]");
				}

				var expectedSuffixOrder = template.Slots.Where(s => !SlotIsPrefix(s)).Select(s => guidMap[s.Name]).ToList();
				var actualSuffixOrder = lcmTemplate.SuffixSlotsRS.Select(s => s.Guid).ToList();
				if (!actualSuffixOrder.SequenceEqual(expectedSuffixOrder))
				{
					throw new ParityMismatchException(
						$"AffixTemplate \"{template.Name}\": SuffixSlotsRS guid order [{string.Join(",", actualSuffixOrder)}] " +
						$"does not match the fixture's declared slot order mapped through guidMap [{string.Join(",", expectedSuffixOrder)}]");
				}
			}

			// (c) each slot rule's MoInflAffMsa.SlotsRC contains exactly its fixture slot's guid.
			foreach (var template in grammar.AffixTemplates)
			{
				foreach (var slot in template.Slots)
				{
					var slotGuid = guidMap[slot.Name];
					foreach (var ruleId in slot.RuleIds)
					{
						var entry = (ILexEntry)Resolve(ruleId, "LexEntry");
						var msa = (IMoInflAffMsa)entry.MorphoSyntaxAnalysesOC.First();
						var slotGuids = msa.SlotsRC.Select(s => s.Guid).ToList();
						if (slotGuids.Count != 1 || slotGuids[0] != slotGuid)
						{
							throw new ParityMismatchException(
								$"MorphologicalRule \"{ruleId}\": MoInflAffMsa.SlotsRC is [{string.Join(",", slotGuids)}], " +
								$"expected exactly [{slotGuid}] (slot \"{slot.Name}\")");
						}
					}
				}
			}

			// (c2) each rule in no slot is a MoDerivAffMsa (not a slotless MoInflAffMsa, which HCLoader loads as partial) whose From and To
			// parts of speech are the fixture's required and output ones.
			foreach (var rule in grammar.MorphologicalRules.Values.Where(r => r.IsDerivational))
			{
				var entry = (ILexEntry)Resolve(rule.Id, "LexEntry");
				if (!(entry.MorphoSyntaxAnalysesOC.First() is IMoDerivAffMsa derivMsa))
					throw new ParityMismatchException($"MorphologicalRule \"{rule.Id}\": the authored MSA is a {entry.MorphoSyntaxAnalysesOC.First().ClassName}, expected a MoDerivAffMsa");
				Guid? Expected(string posId) => posId == null ? (Guid?)null : guidMap[posId];
				if (derivMsa.FromPartOfSpeechRA?.Guid != Expected(rule.RequiredPartOfSpeechId))
					throw new ParityMismatchException($"MorphologicalRule \"{rule.Id}\": MoDerivAffMsa.FromPartOfSpeechRA is {derivMsa.FromPartOfSpeechRA?.Guid.ToString() ?? "(none)"}, expected {Expected(rule.RequiredPartOfSpeechId)?.ToString() ?? "(none)"}");
				if (derivMsa.ToPartOfSpeechRA?.Guid != Expected(rule.OutputPartOfSpeechId))
					throw new ParityMismatchException($"MorphologicalRule \"{rule.Id}\": MoDerivAffMsa.ToPartOfSpeechRA is {derivMsa.ToPartOfSpeechRA?.Guid.ToString() ?? "(none)"}, expected {Expected(rule.OutputPartOfSpeechId)?.ToString() ?? "(none)"}");
				var expectedMpr = rule.Subrules[0].RequiredMprFeatureIds.Select(id => guidMap[id]).OrderBy(g => g).ToList();
				var actualMpr = derivMsa.FromProdRestrictRC.Select(p => p.Guid).OrderBy(g => g).ToList();
				if (!actualMpr.SequenceEqual(expectedMpr))
					throw new ParityMismatchException($"MorphologicalRule \"{rule.Id}\": MoDerivAffMsa.FromProdRestrictRC is [{string.Join(",", actualMpr)}], expected the required MPR features [{string.Join(",", expectedMpr)}]");
			}

			// (d) each entry's LexemeFormOA + AlternateFormsOS guids match the fixture's allomorph
			// ordering rule (README "author's supported subset": LAST allomorph -> LexemeFormOA,
			// every earlier one -> AlternateFormsOS in order).
			foreach (var lexEntry in grammar.LexicalEntries)
			{
				var entry = (ILexEntry)Resolve(lexEntry.Id, "LexEntry");
				var expectedLexeme = guidMap[lexEntry.Allomorphs[lexEntry.Allomorphs.Count - 1].Id];
				if (entry.LexemeFormOA.Guid != expectedLexeme)
				{
					throw new ParityMismatchException(
						$"LexicalEntry \"{lexEntry.Id}\": LexemeFormOA guid {entry.LexemeFormOA.Guid} does not match the fixture's LAST allomorph guid {expectedLexeme}");
				}
				var expectedAlternates = lexEntry.Allomorphs.Take(lexEntry.Allomorphs.Count - 1).Select(a => guidMap[a.Id]).ToList();
				var actualAlternates = entry.AlternateFormsOS.Select(f => f.Guid).ToList();
				if (!actualAlternates.SequenceEqual(expectedAlternates))
				{
					throw new ParityMismatchException(
						$"LexicalEntry \"{lexEntry.Id}\": AlternateFormsOS guid order [{string.Join(",", actualAlternates)}] " +
						$"does not match the fixture's earlier-allomorph order [{string.Join(",", expectedAlternates)}]");
				}
			}

			report["guidMapVerifiedCount"] = guidMap.Count;
		}
	}
}
