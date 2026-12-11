using System;
using System.Collections.Generic;
using System.Linq;
using System.Xml.Linq;

namespace XampleProjector
{
	/// <summary>
	/// Parses and validates a HermitCrabInput grammar.xml against the supported subset `author`
	/// can represent in LibLCM. Every refusal is a <see cref="GrammarAuthorException"/> naming the
	/// offending element/attribute and its id, thrown as soon as the first unsupported construct is
	/// found (document order) -- no partial LCM project is ever created for a refused grammar,
	/// because this whole pass touches no FieldWorks type at all.
	/// </summary>
	internal static class GrammarParser
	{
		private sealed class ParseCtx
		{
			internal HashSet<string> PartOfSpeechIds;
			internal HashSet<string> MprFeatureIds;
			internal HashSet<string> FeaturelessFeatureClassIds;
			internal HashSet<string> FeaturedFeatureClassIds;
			internal HashSet<string> SegmentClassIds;
			internal HashSet<string> SegmentIds;
			internal Dictionary<string, string> SegmentRepresentations;
			internal Dictionary<string, string> SeenIds;
			internal Func<bool> GuessingOn;
			internal bool? Guessing;
		}

		internal static GrammarModel Parse(XDocument doc, Func<bool> guessingOn = null)
		{
			var languages = doc.Root.Elements("Language").ToList();
			if (languages.Count != 1)
				throw new GrammarAuthorException($"HermitCrabInput: expected exactly 1 Language element, found {languages.Count}");
			var language = languages[0];

			// The DTD types "id" as document-global, but DtdProcessing.Ignore (LoadGrammarDocument)
			// means nothing enforces that. This single dictionary also covers every other string
			// AuthorResult.GuidMap will ever be keyed by -- AffixTemplate/Slot Name text and the
			// synthetic morphemeCoOccurrence[i]/allomorphCoOccurrence[i] keys -- since none of
			// those have a DTD id attribute either.
			var seenIds = new Dictionary<string, string>();

			// An empty <HeadFeatures /> is what HCLoader writes for a project with no syntactic features; only a real feature system is unsupported.
			if (language.Element("HeadFeatures")?.HasElements == true)
				RefuseIfPresent(language, "HeadFeatures");
			RefuseIfPresent(language, "FootFeatures");
			RefuseIfPresent(language, "StemNames");
			RefuseIfPresent(language, "Families");
			RefuseIfPresent(language, "SyntacticRules");

			var languageName = (string)language.Element("Name");

			var phonologicalFeatures = ParsePhonologicalFeatureSystem(language, seenIds);

			var partsOfSpeech = ParsePartsOfSpeech(language, seenIds);
			var mprFeatures = ParseMprFeatures(language, seenIds);

			var allStrata = language.Element("Strata")?.Elements("Stratum").ToList() ?? new List<XElement>();
			// HCLoader always ends the language with an empty Surface stratum (HCLoader.cs:246); one with no rules, entries or templates
			// cannot change a parse, so it is checked empty here and then set aside.
			var surfaceStratum = allStrata.Count >= 2 && IsSurfaceStratumName((string)allStrata[allStrata.Count - 1].Element("Name")) ? allStrata[allStrata.Count - 1] : null;
			var strata = surfaceStratum == null ? allStrata : allStrata.Take(allStrata.Count - 1).ToList();
			// Any number of strata, then optionally the Clitics stratum HCLoader emits for FieldWorks enclitic entries (HCLoader.cs:243 creates it,
			// last, named "Clitics"; the CreateStrata insert keeps it last, HCLoader.cs:388-390). The conformance suite suffixes every name of a
			// merged cell ("Clitics_<cell>"), so that form names the same stratum. More than one stratum before it is the HC/Strata layout.
			var cliticStratum = strata.Count >= 2 && IsCliticsStratumName((string)strata[strata.Count - 1].Element("Name")) ? strata[strata.Count - 1] : null;
			var mainStrata = cliticStratum == null ? strata : strata.Take(strata.Count - 1).ToList();
			if (mainStrata.Count == 0 || mainStrata.Any(st => IsCliticsStratumName((string)st.Element("Name"))))
				throw new GrammarAuthorException(CustomStrataRefusal(strata, allStrata.Count));
			var stratum = mainStrata[0];
			CheckStrataSharedShape(mainStrata);
			RefuseIfInactive(stratum, "Stratum");
			if (surfaceStratum != null)
				CheckSurfaceStratumEmpty(surfaceStratum, stratum);
			if (cliticStratum != null)
			{
				RefuseIfInactive(cliticStratum, "Stratum \"Clitics\"");
				if ((string)cliticStratum.Attribute("characterDefinitionTable") != (string)stratum.Attribute("characterDefinitionTable"))
					throw new GrammarAuthorException("Stratum \"Clitics\": characterDefinitionTable differs from the first Stratum's (unsupported -- HCLoader gives every stratum the one character definition table, HCLoader.cs:240-246, so the boundary markers and graphemes cannot differ per stratum)");
				if ((string)cliticStratum.Attribute("phonologicalRules") != null || (string)cliticStratum.Attribute("cyclicity") == "cyclic")
					throw new GrammarAuthorException("Stratum \"Clitics\": phonologicalRules and cyclicity=\"cyclic\" are unsupported");
				if (cliticStratum.Element("AffixTemplates") != null)
					throw new GrammarAuthorException("Stratum \"Clitics\": AffixTemplates are unsupported (an enclitic is applied from the stratum's rule list, not from a slot)");
			}

			var unmapped = new List<string>();
			var morphRuleOrder = (string)stratum.Attribute("morphologicalRuleOrder");
			if (morphRuleOrder != null)
				unmapped.Add($"Stratum@morphologicalRuleOrder=\"{morphRuleOrder}\" (ignored; FieldWorks has no equivalent)");
			var stratumRuleList = (string)stratum.Attribute("morphologicalRules");
			if (stratumRuleList != null)
				unmapped.Add($"Stratum@morphologicalRules=\"{stratumRuleList}\" (only the unslotted rules it lists are read, as derivational affixes; its order is not carried, FieldWorks' Morphology stratum is unordered)");
			if ((string)stratum.Attribute("cyclicity") == "cyclic")
				throw new GrammarAuthorException("Stratum@cyclicity=\"cyclic\" is unsupported");

			var charTableId = (string)stratum.Attribute("characterDefinitionTable");
			var charTable = language.Elements("CharacterDefinitionTable").FirstOrDefault(t => (string)t.Attribute("id") == charTableId);
			if (charTable == null)
				throw new GrammarAuthorException($"Stratum references characterDefinitionTable=\"{charTableId}\" which was not found");
			RegisterId(seenIds, charTableId, "CharacterDefinitionTable");
			RefuseIfInactive(charTable, $"CharacterDefinitionTable \"{charTableId}\"");

			var phonemes = ParsePhonemes(charTable, seenIds, phonologicalFeatures);
			var boundaryMarkers = ParseBoundaryMarkers(charTable, seenIds);

			var featurelessFeatureClassIds = new HashSet<string>();
			var featuredFeatureClassIds = new HashSet<string>();
			var segmentClasses = new List<SegmentNaturalClassModel>();
			var featureClasses = new List<FeatureNaturalClassModel>();
			var naturalClassesElem = language.Element("NaturalClasses");
			if (naturalClassesElem != null)
			{
				foreach (var el in naturalClassesElem.Elements())
				{
					if (el.Name == "FeatureNaturalClass")
					{
						var id = (string)el.Attribute("id");
						RegisterId(seenIds, id, "FeatureNaturalClass");
						RefuseIfInactive(el, $"FeatureNaturalClass \"{id}\"");
						if (el.Elements("FeatureValue").Any())
						{
							featuredFeatureClassIds.Add(id);
							featureClasses.Add(new FeatureNaturalClassModel
							{
								Id = id,
								Name = (string)el.Element("Name"),
								FeatureValues = ParseFeatureValues(el, $"FeatureNaturalClass \"{id}\"", phonologicalFeatures),
							});
						}
						else
							featurelessFeatureClassIds.Add(id);
					}
					else if (el.Name == "SegmentNaturalClass")
					{
						var id = (string)el.Attribute("id");
						RegisterId(seenIds, id, "SegmentNaturalClass");
						RefuseIfInactive(el, $"SegmentNaturalClass \"{id}\"");
						var segmentElements = el.Elements("Segment").ToList();
						var segmentsAttribute = (string)el.Attribute("segments");
						if (segmentsAttribute != null && segmentElements.Count > 0)
							throw new GrammarAuthorException($"SegmentNaturalClass \"{id}\": use either the segments attribute or child Segment elements, not both");
						var segmentIds = segmentsAttribute != null
							? segmentsAttribute.Split(',').Select(segmentId => segmentId.Trim()).ToList()
							: segmentElements.Select(segment => (string)segment.Attribute("segment")).ToList();
						if (segmentsAttribute != null && segmentIds.Any(string.IsNullOrWhiteSpace))
							throw new GrammarAuthorException($"SegmentNaturalClass \"{id}\": the segments attribute must contain comma-separated segment ids");
						var phonemeIds = new HashSet<string>(phonemes.Select(phoneme => phoneme.Id));
						foreach (var segmentId in segmentIds)
						{
							if (!phonemeIds.Contains(segmentId))
								throw new GrammarAuthorException($"SegmentNaturalClass \"{id}\": segment \"{segmentId}\" does not name a SegmentDefinition");
						}
						segmentClasses.Add(new SegmentNaturalClassModel
						{
							Id = id,
							Name = (string)el.Element("Name"),
							SegmentIds = segmentIds,
						});
					}
					else
					{
						throw new GrammarAuthorException($"NaturalClasses contains unsupported element <{el.Name}>");
					}
				}
			}

			// HCLoader keys natural classes by Abbreviation (HCLoader.cs:101-103), so two classes that author the same one
			// would silently shadow each other in environments.
			foreach (var group in segmentClasses.Select(c => (c.Id, c.Name)).Concat(featureClasses.Select(f => (f.Id, f.Name)))
				.GroupBy(c => FieldWorksEnvironmentSyntax.Abbreviation(c.Name)).Where(g => g.Count() > 1))
				throw new GrammarAuthorException($"natural classes {string.Join(", ", group.Select(c => "\"" + c.Id + "\""))} share the environment abbreviation \"{group.Key}\" (unsupported: HCLoader resolves an environment's class by Abbreviation)");

			var ctx = new ParseCtx
			{
				PartOfSpeechIds = new HashSet<string>(partsOfSpeech.Select(p => p.Id)),
				MprFeatureIds = new HashSet<string>(mprFeatures.Select(f => f.Id)),
				FeaturelessFeatureClassIds = featurelessFeatureClassIds,
				FeaturedFeatureClassIds = featuredFeatureClassIds,
				SegmentClassIds = new HashSet<string>(segmentClasses.Select(c => c.Id)),
				SegmentIds = new HashSet<string>(phonemes.Select(p => p.Id)),
				SegmentRepresentations = phonemes.ToDictionary(p => p.Id, p => p.Representations.Count > 0 ? p.Representations[0] : ""),
				SeenIds = seenIds,
				GuessingOn = guessingOn,
			};

			var phonologicalRules = PhonologicalRuleParser.Parse(language, mainStrata, new RuleParseContext
			{
				SegmentIds = ctx.SegmentIds,
				SegmentClassIds = ctx.SegmentClassIds,
				FeaturedClassIds = ctx.FeaturedFeatureClassIds,
				FeaturelessClassIds = ctx.FeaturelessFeatureClassIds,
				BoundaryRepresentations = boundaryMarkers.ToDictionary(m => m.Id, m => m.Representation),
				PartOfSpeechIds = ctx.PartOfSpeechIds,
				MprFeatureIds = ctx.MprFeatureIds,
				PhonologicalFeatureIds = new HashSet<string>(phonologicalFeatures.Select(f => f.Id)),
				SeenIds = seenIds,
			});

			var rules = new Dictionary<string, MorphologicalRuleModel>();
			foreach (var mainStratum in mainStrata)
				ParseStratumRules(mainStratum, clitic: false);
			if (cliticStratum != null)
			{
				ParseStratumRules(cliticStratum, clitic: true);
				// The engine applies a Clitics-stratum rule only if the stratum lists it; HCLoader's own stratum is filled
				// the same way, so a rule left out of the list would author an enclitic that never applies.
				var cliticListed = SplitIds((string)cliticStratum.Attribute("morphologicalRules"));
				foreach (var clitic in rules.Values.Where(r => r.IsClitic))
				{
					if (!cliticListed.Contains(clitic.Id))
						throw new GrammarAuthorException($"MorphologicalRule \"{clitic.Id}\": a rule of the Clitics stratum must be listed in that Stratum's morphologicalRules");
				}
				foreach (var id in cliticListed.Where(id => !(rules.TryGetValue(id, out var listed) && listed.IsClitic)))
					throw new GrammarAuthorException($"Stratum \"Clitics\" morphologicalRules lists \"{id}\", which is not one of its MorphologicalRules");
			}

			void ParseStratumRules(XElement stratumElement, bool clitic)
			{
				var definitions = stratumElement.Element("MorphologicalRuleDefinitions");
				if (definitions == null)
					return;
				foreach (var el in definitions.Elements())
				{
					if (el.Name != "MorphologicalRule")
					{
						throw new GrammarAuthorException(
							$"MorphologicalRuleDefinitions contains unsupported element <{el.Name}> (id=\"{(string)el.Attribute("id")}\") -- only MorphologicalRule is supported in this slice");
					}
					var rule = ParseMorphologicalRule(el, ctx, clitic);
					if (rules.ContainsKey(rule.Id))
						throw new GrammarAuthorException($"MorphologicalRule \"{rule.Id}\" is defined in both strata");
					rules[rule.Id] = rule;
				}
			}

			var templates = new List<AffixTemplateModel>();
			var referencedRuleIds = new HashSet<string>();
			var templateNamesByStratum = mainStrata.Select(_ => new List<string>()).ToList();
			for (var stratumIndex = 0; stratumIndex < mainStrata.Count; stratumIndex++)
			{
				var templatesElem = mainStrata[stratumIndex].Element("AffixTemplates");
				if (templatesElem == null)
					continue;
				foreach (var te in templatesElem.Elements("AffixTemplate"))
				{
					var templateName = (string)te.Element("Name");
					RefuseIfInactive(te, $"AffixTemplate \"{templateName}\"");
					RegisterId(seenIds, templateName, "AffixTemplate");
					if ((string)te.Attribute("requiredSubcategorizedRules") != null)
						throw new GrammarAuthorException($"AffixTemplate \"{templateName}\": requiredSubcategorizedRules is unsupported (SyntacticRules unsupported)");

					var slots = new List<SlotModel>();
					foreach (var se in te.Elements("Slot"))
					{
						var slotName = (string)se.Element("Name");
						RefuseIfInactive(se, $"Slot \"{slotName}\"");
						RegisterId(seenIds, slotName, "Slot");
						var ruleIds = SplitIds((string)se.Attribute("morphologicalRules"));
						// A slot without rules has no rule to read its direction from; the author-only
						// direction attribute names it.
						var slotDirection = (string)se.Attribute("direction");
						if (ruleIds.Count == 0 && slotDirection != "prefix" && slotDirection != "suffix")
							throw new GrammarAuthorException($"Slot \"{slotName}\": a slot with no morphologicalRules requires direction=\"prefix\" or \"suffix\"");
						foreach (var rid in ruleIds)
						{
							if (!rules.ContainsKey(rid))
								throw new GrammarAuthorException($"AffixTemplate \"{templateName}\" slot \"{slotName}\" references unknown MorphologicalRule \"{rid}\"");
							if (rules[rid].IsClitic)
								throw new GrammarAuthorException($"AffixTemplate \"{templateName}\" slot \"{slotName}\" references clitic MorphologicalRule \"{rid}\" (unsupported -- a FieldWorks enclitic is not slotted)");
							referencedRuleIds.Add(rid);
						}
						// A slot has exactly one of PrefixSlotsRS/SuffixSlotsRS to be added to.
						var directions = ruleIds.Select(rid => rules[rid].Subrules[0].IsPrefix).Distinct().ToList();
						if (directions.Count > 1)
							throw new GrammarAuthorException($"Slot \"{slotName}\" mixes prefix and suffix rules (unsupported)");
						var slotIsPrefix = directions.Count == 1 ? directions[0] : slotDirection == "prefix";
						if (directions.Count == 1 && slotDirection != null && (slotDirection == "prefix") != slotIsPrefix)
							throw new GrammarAuthorException($"Slot \"{slotName}\": direction=\"{slotDirection}\" contradicts its rules");
						slots.Add(new SlotModel
						{
							Name = slotName,
							Optional = (string)se.Attribute("optional") == "true",
							IsPrefix = slotIsPrefix,
							RuleIds = ruleIds,
						});
					}
					templateNamesByStratum[stratumIndex].Add(templateName);
					templates.Add(new AffixTemplateModel
					{
						Name = templateName,
						RequiredPartOfSpeechId = (string)te.Attribute("requiredPartsOfSpeech"),
						Slots = slots,
					});
				}
			}

			// HCLoader puts a rule that no slot names into the Morphology stratum's own rule list: a derivational affix
			// (MoDerivAffMsa, HCLoader.cs:932-933, 965-973) or a slotless inflectional one (partial, refused above). With several strata
			// the rule belongs to the one stratum that lists it (HC/Strata moves it there by name, MoveRule).
			var stratumListed = mainStrata.Select(st => SplitIds((string)st.Attribute("morphologicalRules"))).ToList();
			var derivationalByStratum = mainStrata.Select(_ => new List<string>()).ToList();
			foreach (var rule in rules.Values.Where(r => !r.IsClitic && !referencedRuleIds.Contains(r.Id)))
			{
				if (rule.Subrules[0].IsCircumfix)
					throw new GrammarAuthorException($"MorphologicalRule \"{rule.Id}\" is not referenced by any AffixTemplate slot and is a circumfix (unsupported -- only a prefix or suffix rule is authored as a derivational affix)");
				var listing = Enumerable.Range(0, mainStrata.Count).Where(i => stratumListed[i].Contains(rule.Id)).ToList();
				if (listing.Count == 0)
					throw new GrammarAuthorException($"MorphologicalRule \"{rule.Id}\" is not referenced by any AffixTemplate slot and is not listed in {(mainStrata.Count == 1 ? "the" : "any")} Stratum's morphologicalRules (unsupported -- FieldWorks applies every derivational affix, so a rule no stratum lists cannot be authored)");
				if (listing.Count > 1)
					throw new GrammarAuthorException($"MorphologicalRule \"{rule.Id}\" is listed by {listing.Count} strata ({string.Join(", ", listing.Select(i => "\"" + (string)mainStrata[i].Element("Name") + "\""))}) and is in no template slot (unsupported -- FieldWorks holds a derivational affix in one stratum, so a rule applied in two strata cannot be authored)");
				// HCLoader makes every stratum unordered (HCLoader.cs:240, 387); an unslotted rule in a stratum of another order would author but apply differently.
				var listingStratum = mainStrata[listing[0]];
				var order = (string)listingStratum.Attribute("morphologicalRuleOrder");
				if (order != null && order != "unordered")
					throw new GrammarAuthorException($"MorphologicalRule \"{rule.Id}\" is in no template slot, and Stratum \"{(string)listingStratum.Element("Name")}\" has morphologicalRuleOrder=\"{order}\" (unsupported -- FieldWorks' Morphology stratum is always unordered, HCLoader.cs:240, so the rule order cannot be authored)");
				rule.IsDerivational = true;
				derivationalByStratum[listing[0]].Add(rule.Id);
			}

			foreach (var rule in rules.Values.Where(r => !r.IsDerivational))
			{
				if (rule.OutputPartOfSpeechId != null && rule.RequiredPartOfSpeechId != rule.OutputPartOfSpeechId)
				{
					throw new GrammarAuthorException(
						$"MorphologicalRule \"{rule.Id}\": requiredPartsOfSpeech=\"{rule.RequiredPartOfSpeechId}\" != outputPartOfSpeech=\"{rule.OutputPartOfSpeechId}\" (unsupported for a slot rule -- an inflectional affix cannot change the part of speech; omit outputPartOfSpeech for no change)");
				}
			}

			var entriesByStratum = mainStrata.Select(st => ParseLexicalEntries(st, ctx)).ToList();
			var lexicalEntries = entriesByStratum.SelectMany(e => e).ToList();
			if (cliticStratum != null)
				lexicalEntries = lexicalEntries.Concat(ParseLexicalEntries(cliticStratum, ctx, inClitics: true)).ToList();

			// A MorphemeCoOccurrenceRule references a MorphologicalRule or LexicalEntry id; an
			// AllomorphCoOccurrenceRule references a MorphologicalSubrule or Allomorph id.
			var morphemeIds = new HashSet<string>(rules.Keys);
			foreach (var entry in lexicalEntries)
				morphemeIds.Add(entry.Id);

			var allomorphIds = new HashSet<string>();
			foreach (var rule in rules.Values)
				foreach (var subrule in rule.Subrules)
					allomorphIds.Add(subrule.Id);
			foreach (var entry in lexicalEntries)
				foreach (var allo in entry.Allomorphs)
					allomorphIds.Add(allo.Id);

			var morphemeRules = ParseCoOccurrenceRules(language.Element("MorphemeCoOccurrenceRules"), isAllomorph: false, morphemeIds);
			var allomorphRules = ParseCoOccurrenceRules(language.Element("AllomorphCoOccurrenceRules"), isAllomorph: true, allomorphIds);

			// Neither DTD element carries an id attribute -- AuthorResult.Note keys these by
			// document order instead, so that key space is registered here too.
			for (var i = 0; i < morphemeRules.Count; i++)
				RegisterId(seenIds, $"morphemeCoOccurrence[{i}]", "MorphemeCoOccurrenceRule");
			for (var i = 0; i < allomorphRules.Count; i++)
				RegisterId(seenIds, $"allomorphCoOccurrence[{i}]", "AllomorphCoOccurrenceRule");

			return new GrammarModel
			{
				LanguageName = languageName,
				PartsOfSpeech = partsOfSpeech,
				Phonemes = phonemes,
				PhonologicalFeatures = phonologicalFeatures,
				BoundaryMarkers = boundaryMarkers,
				NaturalClasses = segmentClasses,
				FeatureNaturalClasses = featureClasses,
				MprFeatures = mprFeatures,
				PhonologicalRules = phonologicalRules,
				Strata = mainStrata.Select((st, i) => new StratumModel
				{
					Name = (string)st.Element("Name"),
					DerivationalRuleIds = derivationalByStratum[i],
					PhonologicalRuleIds = SplitIds((string)st.Attribute("phonologicalRules")),
					EntryIds = entriesByStratum[i].Select(e => e.Id).ToList(),
					TemplateNames = templateNamesByStratum[i],
				}).ToList(),
				MorphologicalRules = rules,
				AffixTemplates = templates,
				LexicalEntries = lexicalEntries,
				MorphemeCoOccurrenceRules = morphemeRules,
				AllomorphCoOccurrenceRules = allomorphRules,
				Unmapped = unmapped,
			};
		}

		/// <summary>"Surface", or the merged-cell form "Surface_&lt;suffix&gt;".</summary>
		private static bool IsSurfaceStratumName(string name)
		{
			return name == "Surface" || (name != null && name.StartsWith("Surface_", StringComparison.Ordinal));
		}

		/// <summary>
		/// HCLoader's Surface stratum holds nothing (HCLoader.cs:246) and is kept by the writer; a fixture's has to be as empty, on the one table,
		/// or it is a stratum FieldWorks cannot author.
		/// </summary>
		private static void CheckSurfaceStratumEmpty(XElement surface, XElement first)
		{
			RefuseIfInactive(surface, "Stratum \"Surface\"");
			if ((string)surface.Attribute("characterDefinitionTable") != (string)first.Attribute("characterDefinitionTable"))
				throw new GrammarAuthorException("Stratum \"Surface\": characterDefinitionTable differs from the first Stratum's (unsupported -- HCLoader gives every stratum the one character definition table, HCLoader.cs:240-246, so the boundary markers and graphemes cannot differ per stratum)");
			foreach (var attribute in new[] { "morphologicalRules", "phonologicalRules" })
			{
				if (SplitIds((string)surface.Attribute(attribute)).Count > 0)
					throw new GrammarAuthorException($"Stratum \"Surface\": {attribute} is not empty (unsupported -- HCLoader's Surface stratum is always empty, HCLoader.cs:246)");
			}
			if ((string)surface.Attribute("cyclicity") == "cyclic")
				throw new GrammarAuthorException("Stratum \"Surface\": cyclicity=\"cyclic\" is unsupported (HCLoader never sets it)");
			var extra = surface.Elements().FirstOrDefault(e => e.Name != "Name" && (e.HasElements || !string.IsNullOrWhiteSpace(e.Value)));
			if (extra != null)
				throw new GrammarAuthorException($"Stratum \"Surface\": <{extra.Name}> is not empty (unsupported -- HCLoader's Surface stratum holds no rules, entries or templates, HCLoader.cs:246)");
		}

		/// <summary>
		/// Names a stratum list the tool cannot lay out: none, or one named Clitics that is not the last. HCLoader's Clitics stratum is created
		/// last and every custom stratum is inserted before it (HCLoader.cs:243, 388-390), so a stratum named Clitics anywhere else would be
		/// authored in a different place.
		/// </summary>
		private static string CustomStrataRefusal(List<XElement> strata, int totalCount)
		{
			var names = string.Join(", ", strata.Select(st => "\"" + (string)st.Element("Name") + "\""));
			return $"Strata: expected one or more Strata then optionally one named \"Clitics\" (or \"Clitics_<suffix>\") and an empty \"Surface\", found {totalCount} [{names}] " +
				"(unsupported -- a stratum named Clitics must be the last one besides Surface, because HCLoader's Clitics stratum is always last, HCLoader.cs:243, 388-390)";
		}

		/// <summary>
		/// What every stratum must share to be authored through the HC/Strata string: HCLoader gives all of them the one character definition table
		/// and the unordered morphological rule order, and sets cyclicity on none (HCLoader.cs:240-246, 387). A fixture that differs on any of them
		/// asks for something FieldWorks cannot hold, so it is refused by name rather than approximated.
		/// </summary>
		private static void CheckStrataSharedShape(List<XElement> mainStrata)
		{
			var tables = mainStrata.Select(st => (string)st.Attribute("characterDefinitionTable")).Distinct().ToList();
			if (tables.Count > 1)
				throw new GrammarAuthorException($"Strata: the strata use {tables.Count} different character definition tables (unsupported -- HCLoader gives every stratum the one table, HCLoader.cs:240-246, so the segments, graphemes and boundary markers cannot differ per stratum)");
			if (mainStrata.Count < 2)
				return;
			foreach (var st in mainStrata)
			{
				var name = (string)st.Element("Name");
				RefuseIfInactive(st, $"Stratum \"{name}\"");
				if ((string)st.Attribute("cyclicity") == "cyclic")
					throw new GrammarAuthorException($"Stratum \"{name}\": cyclicity=\"cyclic\" is unsupported (HCLoader never sets it, so a cyclic stratum cannot be authored)");
				var order = (string)st.Attribute("morphologicalRuleOrder");
				if (order != null && order != "unordered")
					throw new GrammarAuthorException($"Stratum \"{name}\": morphologicalRuleOrder=\"{order}\" is unsupported (HCLoader makes every stratum unordered, HCLoader.cs:240-243, 387, so a per-stratum rule order cannot be authored)");
			}
		}

		/// <summary>"Clitics", or the conformance suite's merged-cell form "Clitics_&lt;suffix&gt;" (every name of a merged cell carries the suffix).</summary>
		private static bool IsCliticsStratumName(string name)
		{
			return name == "Clitics" || (name != null && name.StartsWith("Clitics_", StringComparison.Ordinal));
		}

		private static List<PartOfSpeechModel> ParsePartsOfSpeech(XElement language, Dictionary<string, string> seenIds)
		{
			var container = language.Element("PartsOfSpeech");
			if (container == null)
				throw new GrammarAuthorException("Language has no PartsOfSpeech element");
			return container.Elements("PartOfSpeech")
				.Select(el =>
				{
					var id = (string)el.Attribute("id");
					RegisterId(seenIds, id, "PartOfSpeech");
					return new PartOfSpeechModel { Id = id, Name = (string)el.Element("Name") };
				})
				.ToList();
		}

		private static List<MprFeatureModel> ParseMprFeatures(XElement language, Dictionary<string, string> seenIds)
		{
			var result = new List<MprFeatureModel>();
			var container = language.Element("MorphologicalPhonologicalRuleFeatures");
			if (container == null)
				return result;
			foreach (var el in container.Elements("MorphologicalPhonologicalRuleFeature"))
			{
				var id = (string)el.Attribute("id");
				RegisterId(seenIds, id, "MorphologicalPhonologicalRuleFeature");
				RefuseIfInactive(el, $"MorphologicalPhonologicalRuleFeature \"{id}\"");
				result.Add(new MprFeatureModel { Id = id, Text = (string)el });
			}
			CheckMprFeatureGroups(container, new HashSet<string>(result.Select(f => f.Id)));
			return result;
		}

		/// <summary>
		/// HCLoader builds three MPR feature groups from LCM and no others (HCLoader.cs:181-205): an Any group of inflection classes, an All group
		/// of production restrictions, and an All group of inflection types. author writes every MPR feature as a production restriction, so
		/// the loaded project holds one All group of all of them. A fixture group is representable only when it behaves the same: matchType "all"
		/// (an absent matchType loads as Any, XmlLanguageLoader.cs:105) with the default overwrite output (an Append group has no LCM form),
		/// each feature in at most one group. An All group matches like no group at all (MprFeatureSet.cs:50, :76), and overwrite
		/// matters only when a rule outputs MPR features, which is refused (MorphologicalOutput MPRFeatures), so the split into groups is invisible.
		/// </summary>
		private static void CheckMprFeatureGroups(XElement container, HashSet<string> featureIds)
		{
			var grouped = new Dictionary<string, string>();
			foreach (var group in container.Elements("MorphologicalPhonologicalRuleFeatureGroup"))
			{
				var name = (string)group.Element("Name");
				var label = $"MorphologicalPhonologicalRuleFeatureGroup \"{name}\"";
				var matchType = (string)group.Attribute("matchType");
				if (matchType != "all")
					throw new GrammarAuthorException($"{label}: matchType \"{matchType ?? "(absent, which loads as any, XmlLanguageLoader.cs:105)"}\" is unsupported -- HCLoader builds an Any group only from inflection classes (HCLoader.cs:181-190), and author writes MPR features as production restrictions, which load into an All group (HCLoader.cs:192-199)");
				var outputType = (string)group.Attribute("outputType");
				if (outputType != null && outputType != "overwrite")
					throw new GrammarAuthorException($"{label}: outputType \"{outputType}\" is unsupported -- HCLoader groups load with the default overwrite output (HCLoader.cs:192)");
				var members = SplitIds((string)group.Attribute("features"));
				if (members.Count == 0)
					throw new GrammarAuthorException($"{label}: names no features (HCLoader adds a group only when it has features, HCLoader.cs:198)");
				foreach (var member in members)
				{
					if (!featureIds.Contains(member))
						throw new GrammarAuthorException($"{label}: features references unknown MorphologicalPhonologicalRuleFeature \"{member}\"");
					if (grouped.TryGetValue(member, out var other))
						throw new GrammarAuthorException($"{label}: feature \"{member}\" is already in group \"{other}\" (an LCM project has one group per feature)");
					grouped[member] = name;
				}
			}
		}

		/// <summary>
		/// PhonologicalFeatureSystem/SymbolicFeature -> IFsClosedFeature (+ one IFsSymFeatVal per Symbol) in
		/// LangProject.PhFeatureSystemOA. HCLoader.LoadFeatureSystem (HCLoader.cs:2699-2716, called for the phonological
		/// system at HCLoader.cs:211) reads exactly a closed feature's ValuesOC and the feature's and each value's
		/// Abbreviation, so a SymbolicFeature's Name and each Symbol's text are authored as both Name and Abbreviation.
		/// A defaultSymbol, isActive="no", or any child other than SymbolicFeature (the DTD allows no other) has no LCM
		/// counterpart and is refused rather than guessed.
		/// </summary>
		private static List<PhonologicalFeatureModel> ParsePhonologicalFeatureSystem(XElement language, Dictionary<string, string> seenIds)
		{
			var systems = language.Elements("PhonologicalFeatureSystem").ToList();
			var result = new List<PhonologicalFeatureModel>();
			if (systems.Count == 0)
				return result;
			if (systems.Count > 1)
				throw new GrammarAuthorException($"PhonologicalFeatureSystem: expected at most 1, found {systems.Count} (unsupported -- LangProject has one PhFeatureSystemOA)");
			var system = systems[0];
			RefuseIfInactive(system, "PhonologicalFeatureSystem");
			foreach (var el in system.Elements())
			{
				if (el.Name != "SymbolicFeature")
					throw new GrammarAuthorException($"PhonologicalFeatureSystem contains unsupported element <{el.Name}> (only SymbolicFeature maps to an IFsClosedFeature; HCLoader.cs:2699-2716)");
				var id = (string)el.Attribute("id");
				RegisterId(seenIds, id, "SymbolicFeature");
				RefuseIfInactive(el, $"SymbolicFeature \"{id}\"");
				if ((string)el.Attribute("defaultSymbol") != null)
					throw new GrammarAuthorException($"SymbolicFeature \"{id}\": defaultSymbol is unsupported (an IFsClosedFeature has no default value and HCLoader.LoadFeatureSystem ignores one; HCLoader.cs:2699-2716)");
				var name = ((string)el.Element("Name"))?.Trim();
				if (string.IsNullOrEmpty(name))
					throw new GrammarAuthorException($"SymbolicFeature \"{id}\": empty Name (HCLoader names the feature by its Abbreviation, HCLoader.cs:2706-2707)");
				var symbols = new List<PhonologicalSymbolModel>();
				foreach (var sym in el.Element("Symbols")?.Elements("Symbol") ?? Enumerable.Empty<XElement>())
				{
					var symId = (string)sym.Attribute("id");
					RegisterId(seenIds, symId, "Symbol");
					var text = ((string)sym)?.Trim();
					if (string.IsNullOrEmpty(text))
						throw new GrammarAuthorException($"Symbol \"{symId}\" of SymbolicFeature \"{id}\": empty text (HCLoader names the symbol by its Abbreviation, HCLoader.cs:2705)");
					symbols.Add(new PhonologicalSymbolModel { Id = symId, Text = text });
				}
				if (symbols.Count == 0)
					throw new GrammarAuthorException($"SymbolicFeature \"{id}\": no Symbol elements");
				result.Add(new PhonologicalFeatureModel { Id = id, Name = name, Symbols = symbols });
			}
			return result;
		}

		/// <summary>
		/// FeatureValue children of a SegmentDefinition or FeatureNaturalClass -> IFsClosedValue entries of an IFsFeatStruc
		/// (the shape HCLoader.LoadFeatureStruct reads, HCLoader.cs:2549-2572: one FeatureRA and one ValueRA per spec).
		/// Refused, never guessed: a feature or symbol that does not resolve, a missing or multi-symbol symbolValues
		/// (an IFsClosedValue holds one symbol; HCLoader skips a spec with no value, HCLoader.cs:2556), a symbol of another
		/// feature, a nested FeatureValue (an IFsComplexValue, and the phonological system has no ComplexFeature), isActive="no",
		/// and two values for the same feature.
		/// </summary>
		private static List<FeatureValueModel> ParseFeatureValues(XElement parent, string label, List<PhonologicalFeatureModel> features)
		{
			var values = new List<FeatureValueModel>();
			foreach (var fv in parent.Elements("FeatureValue"))
			{
				var featureId = (string)fv.Attribute("feature");
				var valueLabel = $"{label}: FeatureValue feature=\"{featureId}\"";
				RefuseIfInactive(fv, valueLabel);
				if (fv.Elements().Any())
					throw new GrammarAuthorException($"{valueLabel}: a nested FeatureValue is unsupported (it would be an IFsComplexValue; the phonological feature system has only SymbolicFeatures)");
				var feature = features.FirstOrDefault(f => f.Id == featureId);
				if (feature == null)
					throw new GrammarAuthorException($"{valueLabel}: does not name a SymbolicFeature of the PhonologicalFeatureSystem");
				var symbolIds = SplitIds((string)fv.Attribute("symbolValues"));
				if (symbolIds.Count == 0)
					throw new GrammarAuthorException($"{valueLabel}: no symbolValues (an IFsClosedValue needs one symbol; HCLoader.cs:2556 would drop it silently)");
				if (symbolIds.Count > 1)
					throw new GrammarAuthorException($"{valueLabel}: symbolValues names {symbolIds.Count} symbols [{string.Join(" ", symbolIds)}] (unsupported -- an IFsClosedValue holds exactly one symbol)");
				if (feature.Symbols.All(s => s.Id != symbolIds[0]))
					throw new GrammarAuthorException($"{valueLabel}: symbol \"{symbolIds[0]}\" is not a Symbol of that feature");
				if (values.Any(v => v.FeatureId == featureId))
					throw new GrammarAuthorException($"{valueLabel}: given twice (unsupported -- an IFsFeatStruc holds one value per feature)");
				values.Add(new FeatureValueModel { FeatureId = featureId, SymbolId = symbolIds[0] });
			}
			return values;
		}

		private static List<PhonemeModel> ParsePhonemes(XElement charTable, Dictionary<string, string> seenIds, List<PhonologicalFeatureModel> features)
		{
			var result = new List<PhonemeModel>();
			var segDefs = charTable.Element("SegmentDefinitions");
			if (segDefs == null)
				return result;
			foreach (var el in segDefs.Elements("SegmentDefinition"))
			{
				var id = (string)el.Attribute("id");
				RegisterId(seenIds, id, "SegmentDefinition");
				RefuseIfInactive(el, $"SegmentDefinition \"{id}\"");
				var reps = el.Element("Representations").Elements("Representation").Select(r => (string)r).ToList();
				if (reps.Count == 0)
					throw new GrammarAuthorException($"SegmentDefinition \"{id}\": no Representation elements");
				result.Add(new PhonemeModel { Id = id, Representations = reps, FeatureValues = ParseFeatureValues(el, $"SegmentDefinition \"{id}\"", features) });
			}
			return result;
		}

		private static readonly string[] HcLoaderNullBoundary = { "^0", "*0", "&0", "\u2205" };

		private static List<BoundaryMarkerModel> ParseBoundaryMarkers(XElement charTable, Dictionary<string, string> seenIds)
		{
			var result = new List<BoundaryMarkerModel>();
			var container = charTable.Element("BoundaryDefinitions");
			if (container == null)
				return result;
			foreach (var el in container.Elements("BoundaryDefinition"))
			{
				var id = (string)el.Attribute("id");
				RegisterId(seenIds, id, "BoundaryDefinition");
				RefuseIfInactive(el, $"BoundaryDefinition \"{id}\"");
				var reps = el.Element("Representations").Elements("Representation").Select(r => (string)r).ToList();
				// HCLoader adds these two itself to every character table (the null boundary and ".", HCLoader.cs:2759-2760), so a table the
				// writer emitted carries them; they are not authored, and a reference to one is refused where it is read.
				if (reps.SequenceEqual(HcLoaderNullBoundary) || (reps.Count == 1 && reps[0] == "."))
				{
					continue;
				}
				if (reps.Count != 1 || (reps[0] != "+" && reps[0] != "#"))
				{
					throw new GrammarAuthorException(
						$"BoundaryDefinition \"{id}\": representation \"{string.Join(",", reps)}\" is not \"+\" or \"#\" (unsupported -- only the well-known morph/word boundary markers are supported)");
				}
				result.Add(new BoundaryMarkerModel { Id = id, Representation = reps[0] });
			}
			return result;
		}

		private static MorphologicalRuleModel ParseMorphologicalRule(XElement el, ParseCtx ctx, bool isClitic)
		{
			var id = (string)el.Attribute("id");
			RegisterId(ctx.SeenIds, id, "MorphologicalRule");
			RefuseIfInactive(el, $"MorphologicalRule \"{id}\"");
			if ((string)el.Attribute("partial") == "true")
				throw new GrammarAuthorException($"MorphologicalRule \"{id}\": partial=\"true\" is unsupported");
			if ((string)el.Attribute("isCliticRule") != null)
				throw new GrammarAuthorException($"MorphologicalRule \"{id}\": isCliticRule is unsupported (HCLoader never sets it; put an enclitic rule in a Stratum named Clitics)");
			if ((string)el.Attribute("requiredStemName") != null)
				throw new GrammarAuthorException($"MorphologicalRule \"{id}\": requiredStemName is unsupported (StemNames unsupported)");
			if ((string)el.Attribute("requiredSubcategorizedRules") != null || (string)el.Attribute("outputSubcategorization") != null)
				throw new GrammarAuthorException($"MorphologicalRule \"{id}\": subcategorization attributes are unsupported (SyntacticRules unsupported)");
			if ((string)el.Attribute("outputObligatoryFeatures") != null)
				throw new GrammarAuthorException($"MorphologicalRule \"{id}\": outputObligatoryFeatures is unsupported (feature systems unsupported)");

			RefuseIfPresent(el, "OutputSubcategorizationOverrides", $"MorphologicalRule \"{id}\"");
			RefuseIfPresent(el, "OutputHeadFeatures", $"MorphologicalRule \"{id}\"");
			RefuseIfPresent(el, "OutputFootFeatures", $"MorphologicalRule \"{id}\"");
			RefuseIfPresent(el, "RequiredHeadFeatures", $"MorphologicalRule \"{id}\"");
			RefuseIfPresent(el, "RequiredFootFeatures", $"MorphologicalRule \"{id}\"");
			RefuseIfPresent(el, "Properties", $"MorphologicalRule \"{id}\"");

			RefuseNonDefaultRepeatLimit(el, id);

			var requiredPos = (string)el.Attribute("requiredPartsOfSpeech");
			// HCLoader.LoadInflAffixProcessRule (HCLoader.cs:1025-1048) sets only RequiredSyntacticFeatureStruct for a
			// slot (inflectional) rule and never OutSyntacticFeatureStruct, and XmlLanguageWriter.WritePartsOfSpeechIfPresent
			// (XmlLanguageWriter.cs:654) then writes no outputPartOfSpeech: an absent or empty attribute means "no part-of-speech change".
			var outputPos = (string)el.Attribute("outputPartOfSpeech");
			if (string.IsNullOrEmpty(outputPos))
				outputPos = null;
			if (requiredPos != null && !ctx.PartOfSpeechIds.Contains(requiredPos))
				throw new GrammarAuthorException($"MorphologicalRule \"{id}\": requiredPartsOfSpeech=\"{requiredPos}\" is not a declared PartOfSpeech");
			if (outputPos != null && !ctx.PartOfSpeechIds.Contains(outputPos))
				throw new GrammarAuthorException($"MorphologicalRule \"{id}\": outputPartOfSpeech=\"{outputPos}\" is not a declared PartOfSpeech");

			var subrulesEl = el.Element("MorphologicalSubrules");
			var subrules = subrulesEl.Elements("MorphologicalSubrule").Select(s => ParseSubrule(s, id, ctx)).ToList();
			if (subrules.Count == 0)
				throw new GrammarAuthorException($"MorphologicalRule \"{id}\": no MorphologicalSubrule elements");

			var mprSets = subrules
				.Select(s => string.Join(" ", s.RequiredMprFeatureIds.OrderBy(x => x, StringComparer.Ordinal)))
				.Distinct()
				.ToList();
			if (mprSets.Count > 1)
			{
				throw new GrammarAuthorException(
					$"MorphologicalRule \"{id}\": requiredMPRFeatures differ across subrules (unsupported -- FieldWorks' FromProdRestrictRC applies to the whole affix, not per subrule)");
			}

			if (isClitic)
			{
				if (requiredPos != null || outputPos != null)
					throw new GrammarAuthorException($"MorphologicalRule \"{id}\": a Clitics-stratum rule with requiredPartsOfSpeech/outputPartOfSpeech is unsupported (HCLoader emits an enclitic without a part of speech)");
				var only = subrules.Count == 1 ? subrules[0] : null;
				if (only == null || only.IsPrefix || only.IsCircumfix)
					throw new GrammarAuthorException($"MorphologicalRule \"{id}\": a Clitics-stratum rule is supported only as one suffix subrule (an enclitic); a proclitic, a circumfix or several subrules is unsupported");
				if (only.InsertShape != null && only.InsertShape.Contains("+"))
					throw new GrammarAuthorException($"MorphologicalRule \"{id}\": a clitic rule's inserted shape \"{only.InsertShape}\" has a morph boundary (unsupported -- HCLoader adds its own, HCLoader.cs:1623, and the paired stem entry must carry the bare form)");
				if (only.RequiredEnvironments.Count != 0 || only.RequiredMprFeatureIds.Count != 0)
					throw new GrammarAuthorException($"MorphologicalRule \"{id}\": a clitic subrule with RequiredEnvironments or requiredMPRFeatures is unsupported");
			}

			return new MorphologicalRuleModel
			{
				Id = id,
				IsClitic = isClitic,
				RequiredPartOfSpeechId = requiredPos,
				OutputPartOfSpeechId = outputPos,
				MorphemeId = (string)el.Element("MorphemeId"),
				Gloss = (string)el.Element("Gloss"),
				Subrules = subrules,
			};
		}

		private static SubruleModel ParseSubrule(XElement subEl, string ruleId, ParseCtx ctx)
		{
			var id = (string)subEl.Attribute("id");
			var label = $"MorphologicalRule \"{ruleId}\" subrule \"{id}\"";
			RegisterId(ctx.SeenIds, id, "MorphologicalSubrule");
			RefuseIfInactive(subEl, label);
			RefuseIfPresent(subEl, "VariableFeatures", label);
			RefuseIfPresent(subEl, "RequiredHeadFeatures", label);
			RefuseIfPresent(subEl, "RequiredFootFeatures", label);
			RefuseIfPresent(subEl, "ExcludedEnvironments", label);
			RefuseIfPresent(subEl, "Properties", label);

			var inputEl = subEl.Element("MorphologicalInput");
			if ((string)inputEl.Attribute("excludedMPRFeatures") != null)
				throw new GrammarAuthorException($"{label}: excludedMPRFeatures is unsupported");
			var requiredMpr = SplitIds((string)inputEl.Attribute("requiredMPRFeatures"));
			foreach (var f in requiredMpr)
			{
				if (!ctx.MprFeatureIds.Contains(f))
					throw new GrammarAuthorException($"{label}: requiredMPRFeatures references unknown feature \"{f}\"");
			}

			var sequences = inputEl.Elements("PhoneticSequence").ToList();
			if (sequences.Count != 1)
			{
				throw new GrammarAuthorException(
					$"{label}: MorphologicalInput must have exactly 1 PhoneticSequence, found {sequences.Count} (unsupported)");
			}

			var outputEl = subEl.Element("MorphologicalOutput");
			if ((string)outputEl.Attribute("MPRFeatures") != null)
			{
				throw new GrammarAuthorException(
					$"{label}: MorphologicalOutput declares MPRFeatures (unsupported -- an inflectional/slot affix cannot set MPR features in FieldWorks)");
			}
			var redup = (string)outputEl.Attribute("redupMorphType");
			if (redup != null && redup != "implicit")
				throw new GrammarAuthorException($"{label}: redupMorphType=\"{redup}\" is unsupported");

			var outChildren = outputEl.Elements().ToList();
			string circumfixSuffixShape = null;
			if (outChildren.Count == 3 && outChildren[0].Name == "InsertSegments" && outChildren[1].Name == "CopyFromInput" && outChildren[2].Name == "InsertSegments")
			{
				// A circumfix pairing (one prefix half x one suffix half), as HCLoader emits it
				// (HCLoader.LoadCircumfixAffixProcessAllomorph).
				circumfixSuffixShape = (string)outChildren[2].Element("PhoneticShape");
				outChildren = outChildren.Take(2).ToList();
			}
			if (outChildren.Count != 2)
			{
				throw new GrammarAuthorException(
					$"{label}: MorphologicalOutput must have exactly 2 children, found {outChildren.Count} (only InsertSegments+CopyFromInput or CopyFromInput+InsertSegments are supported)");
			}
			bool isPrefix;
			XElement insertEl;
			if (outChildren[0].Name == "InsertSegments" && outChildren[1].Name == "CopyFromInput")
			{
				isPrefix = true;
				insertEl = outChildren[0];
			}
			else if (outChildren[0].Name == "CopyFromInput" && outChildren[1].Name == "InsertSegments")
			{
				isPrefix = false;
				insertEl = outChildren[1];
			}
			else
			{
				throw new GrammarAuthorException(
					$"{label}: unsupported MorphologicalOutput shape <{outChildren[0].Name}>+<{outChildren[1].Name}> (only InsertSegments+CopyFromInput or CopyFromInput+InsertSegments are supported)");
			}
			var insertShape = (string)insertEl.Element("PhoneticShape");
			// Refused here, before LibLCM is touched, when the shape is not one affix form plus the boundary HCLoader adds.
			AffixBoundary.Form(insertShape, isPrefix, label);
			if (circumfixSuffixShape != null)
				AffixBoundary.Form(circumfixSuffixShape, false, label);

			var environments = new List<EnvironmentModel>();
			var reqEnvEl = subEl.Element("RequiredEnvironments");
			if (reqEnvEl != null)
			{
				foreach (var envEl in reqEnvEl.Elements("Environment"))
					environments.Add(ParseEnvironment(envEl, ctx, label));
			}

			// HCLoader.LoadFormAffixProcessAllomorph writes an affix environment's stem-side context into the input pattern
			// rather than as an environment, so a pattern other than the any-stem one is that context folded back out.
			var stemSide = ParseStemPattern(sequences[0], isPrefix, circumfixSuffixShape != null, label, ctx);
			if (stemSide != null)
			{
				if (environments.Count > 1)
					throw new GrammarAuthorException($"{label}: a stem pattern carrying context and more than one RequiredEnvironment is unsupported (HCLoader gives an allomorph copy one environment, whose stem side is the pattern)");
				if (environments.Count == 1)
				{
					var other = environments[0];
					var otherHasStemSide = isPrefix ? other.RightTerms.Count > 0 || other.RightAnchoredAtWordEnd : other.LeftTerms.Count > 0 || other.LeftAnchoredAtWordStart;
					if (otherHasStemSide)
						throw new GrammarAuthorException($"{label}: the stem pattern carries the {(isPrefix ? "right" : "left")} context and RequiredEnvironments also has one (unsupported -- HCLoader writes each side once)");
					if (isPrefix)
					{
						other.RightTerms = stemSide.RightTerms;
						other.RightAnchoredAtWordEnd = stemSide.RightAnchoredAtWordEnd;
					}
					else
					{
						other.LeftTerms = stemSide.LeftTerms;
						other.LeftAnchoredAtWordStart = stemSide.LeftAnchoredAtWordStart;
					}
				}
				else
				{
					environments.Add(stemSide);
				}
			}

			return new SubruleModel
			{
				Id = id,
				IsPrefix = isPrefix,
				InsertShape = insertShape,
				SuffixShape = circumfixSuffixShape,
				RequiredMprFeatureIds = requiredMpr,
				RequiredEnvironments = environments,
			};
		}

		/// <summary>
		/// Validates a subrule's stem pattern. Returns null for the any-stem pattern (one OptionalSegmentSequence[min=1,max=-1]
		/// over a featureless class, HCLoader's AnyPlus), else the environment the folded stem-side context stands for.
		/// HCLoader.LoadFormAffixProcessAllomorph (HCLoader.cs:1600-1655) builds a suffix's stem pattern as
		/// [any-star] + left context (the any-star is absent when the context starts with "#") and a prefix's as
		/// right context + [any-star] (absent when it ends with "#"); HCLoader also adds PrefixNull/SuffixNull (HCLoader.cs:2332-2347), and XmlLanguageWriter.WritePatternNodes writes any Quantifier as an OptionalSegmentSequence, so raw writer output carries extra OptionalSegmentSequence[min=0,max=-1] nodes of BoundaryMarkers around the pattern. The conformance suite's normalised grammars omit them (a 0..n null/boundary run changes nothing); this parser reads the normalised form and refuses raw writer output with the unsupported-element message.
		/// The suffix's right context and the prefix's left context stay environments.
		/// </summary>
		private static EnvironmentModel ParseStemPattern(XElement sequence, bool isPrefix, bool isCircumfix, string label, ParseCtx ctx)
		{
			var children = sequence.Elements().ToList();
			if (children.Count == 1 && children[0].Name == "OptionalSegmentSequence")
			{
				var oss = children[0];
				if ((string)oss.Attribute("min") == "1" && (string)oss.Attribute("max") == "-1")
				{
					var inner = oss.Elements().ToList();
					if (inner.Count != 1 || inner[0].Name != "SimpleContext")
						throw new GrammarAuthorException($"{label}: OptionalSegmentSequence must wrap exactly one SimpleContext (unsupported)");
					RequireFeaturelessClass(inner[0], label, ctx);
					return null;
				}
			}

			if (isCircumfix)
				throw new GrammarAuthorException($"{label}: a circumfix subrule's stem pattern must be the any-stem pattern (a stem-side context on a circumfix is unsupported)");

			bool IsAnyStar(XElement e) =>
				e.Name == "OptionalSegmentSequence" && (string)e.Attribute("min") == "0" && (string)e.Attribute("max") == "-1"
				&& e.Elements().Count() == 1 && e.Elements().First().Name == "SimpleContext"
				&& ctx.FeaturelessFeatureClassIds.Contains((string)e.Elements().First().Attribute("naturalClass"));

			// The any-star runs on the side away from the affix; its absence anchors the context at that word edge.
			var hasAnyStar = children.Count > 0 && IsAnyStar(isPrefix ? children[children.Count - 1] : children[0]);
			var contextNodes = isPrefix
				? children.Take(children.Count - (hasAnyStar ? 1 : 0)).ToList()
				: children.Skip(hasAnyStar ? 1 : 0).ToList();
			if (contextNodes.Count == 0)
			{
				throw new GrammarAuthorException(
					$"{label}: unsupported MorphologicalInput stem pattern (supported: one OptionalSegmentSequence[min=1,max=-1] over a featureless natural class, or " +
					(isPrefix ? "a right context of segment classes, literal segments and optional terms followed by an OptionalSegmentSequence[min=0,max=-1] over a featureless class)" : "an OptionalSegmentSequence[min=0,max=-1] over a featureless class followed by a left context of segment classes, literal segments and optional terms)"));
			}
			var terms = ParseContextTerms(contextNodes, ctx, label, strictOptional: true);
			var anchored = !hasAnyStar;
			return isPrefix
				? new EnvironmentModel { RightTerms = terms, RightAnchoredAtWordEnd = anchored }
				: new EnvironmentModel { LeftTerms = terms, LeftAnchoredAtWordStart = anchored };
		}

		/// <summary>The loaded affix rule's repeat limit is Machine's default 1: HCLoader never sets AffixProcessRule.MaxApplicationCount (it sets it only on compounding rules).</summary>
		private static void RefuseNonDefaultRepeatLimit(XElement rule, string id)
		{
			var limit = (string)rule.Attribute("multipleApplication");
			if (limit == null || limit.Trim() == "1")
				return;
			throw new GrammarAuthorException(
				$"MorphologicalRule \"{id}\": multipleApplication=\"{limit}\" is unsupported. " +
				"Why: FieldWorks' HCLoader reads a repeat limit only for compounding rules (HCLoader.cs:122-123, :1943-1945) and leaves every affix rule at Machine's default of 1 (AffixProcessRule.cs:28), so the authored project applies the affix once where the fixture applies it up to the limit and the parity check fails on the first stacked form; the per-affix AffixRule maxApps setting exists only in unmerged FieldWorks PR #1263. " +
				"Fix: set multipleApplication=\"1\" (or omit it), or wait for FieldWorks #1263.");
		}

		/// <summary>A natural-class pattern root such as "[Any]*" is stored and loads, but a fixture that guesses roots (words.yaml, see GuessingMarker) cannot be reproduced: FieldWorks has no guessing mode.</summary>
		private static void RefuseGuesserPatternRoot(string shape, string entryId, string alloId, ParseCtx ctx)
		{
			if (shape == null || !shape.Contains("[") || ctx.SegmentRepresentations.Values.Any(r => r.Contains("[")))
				return;
			if (ctx.GuessingOn == null)
				return;
			ctx.Guessing = ctx.Guessing ?? ctx.GuessingOn();
			if (!ctx.Guessing.Value)
				return;
			throw new GrammarAuthorException(
				$"LexicalEntry \"{entryId}\" allomorph \"{alloId}\": PhoneticShape \"{shape}\" is a natural-class pattern root and this fixture guesses roots (unsupported). " +
				"Why: FieldWorks has no guessing mode, and an LCM lexical form is segment text, so the authored project never guesses a root and verify-parity would find fewer analyses than the fixture's guessing run (fpc edge-cases/guesser-pattern-root-fallback; words.yaml `guess: true` or `morpher: GuessRoots: true`, conformance PROTOCOL.md section 3). " +
				"Fix: write the root as a literal segment sequence, or turn guessing off in words.yaml (a pattern root alone is authored).");
		}

		private static void RequireFeaturelessClass(XElement simpleContext, string label, ParseCtx ctx)
		{
			var ncId = (string)simpleContext.Attribute("naturalClass");
			if (ctx.FeaturedFeatureClassIds.Contains(ncId))
			{
				throw new GrammarAuthorException(
					$"{label}: stem pattern references FeatureNaturalClass \"{ncId}\" which declares features (unsupported). " +
					"Why: FieldWorks stores no stem-pattern class; HCLoader builds its own featureless \"Any\" (HCLoader.cs:213, :2348-2360), and Machine's synthesis matches by subsumption (Input.cs:58), so a class with features would reject stem segments the authored project accepts. " +
					"Fix: declare the match-anything class with no FeatureValue.");
			}
			if (!ctx.FeaturelessFeatureClassIds.Contains(ncId))
				throw new GrammarAuthorException($"{label}: stem pattern references \"{ncId}\" which is not a featureless FeatureNaturalClass (unsupported)");
		}

		private static EnvironmentModel ParseEnvironment(XElement envElem, ParseCtx ctx, string context)
		{
			var model = new EnvironmentModel();
			var left = envElem.Element("LeftEnvironment");
			if (left != null)
			{
				var (terms, anchored) = ParseEnvironmentSide(left, ctx, context, isLeftSide: true);
				model.LeftTerms = terms;
				model.LeftAnchoredAtWordStart = anchored;
			}
			var right = envElem.Element("RightEnvironment");
			if (right != null)
			{
				var (terms, anchored) = ParseEnvironmentSide(right, ctx, context, isLeftSide: false);
				model.RightTerms = terms;
				model.RightAnchoredAtWordEnd = anchored;
			}
			return model;
		}

		private static (List<EnvironmentTerm> terms, bool anchored) ParseEnvironmentSide(XElement sideElem, ParseCtx ctx, string context, bool isLeftSide)
		{
			var template = sideElem.Element("PhoneticTemplate");
			var seq = template.Element("PhoneticSequence");
			var terms = ParseContextTerms(seq.Elements(), ctx, context, strictOptional: false);
			var anchored = isLeftSide
				? (string)template.Attribute("initialBoundaryCondition") == "true"
				: (string)template.Attribute("finalBoundaryCondition") == "true";
			return (terms, anchored);
		}

		private static List<EnvironmentTerm> ParseContextTerms(IEnumerable<XElement> nodes, ParseCtx ctx, string context, bool strictOptional)
		{
			var terms = new List<EnvironmentTerm>();
			foreach (var child in nodes)
			{
				if (child.Name == "SimpleContext")
				{
					terms.Add(new EnvironmentTerm { NaturalClassId = RequireSegmentClass(child, ctx, context) });
				}
				else if (child.Name == "Segment")
				{
					terms.Add(new EnvironmentTerm { LiteralSegmentId = RequireSegment(child, ctx, context) });
				}
				else if (child.Name == "OptionalSegmentSequence")
				{
					var inner = child.Elements().ToList();
					if (inner.Count != 1)
						throw new GrammarAuthorException($"{context}: environment OptionalSegmentSequence must wrap exactly one term (unsupported)");
					if (strictOptional && ((string)child.Attribute("min") != "0" || (string)child.Attribute("max") != "1"))
						throw new GrammarAuthorException($"{context}: a stem-pattern optional term must be OptionalSegmentSequence min=\"0\" max=\"1\" (unsupported bound)");
					if (inner[0].Name == "SimpleContext")
						terms.Add(new EnvironmentTerm { NaturalClassId = RequireSegmentClass(inner[0], ctx, context), Optional = true });
					else if (inner[0].Name == "Segment")
						terms.Add(new EnvironmentTerm { LiteralSegmentId = RequireSegment(inner[0], ctx, context), Optional = true });
					else
						throw new GrammarAuthorException($"{context}: environment OptionalSegmentSequence wraps unsupported element <{inner[0].Name}>");
				}
				else
				{
					throw new GrammarAuthorException(
						$"{context}: environment contains unsupported element <{child.Name}> (only natural-class contexts, literal segments, and optionality are supported)");
				}
			}
			return terms;
		}

		private static string RequireSegmentClass(XElement simpleContextEl, ParseCtx ctx, string context)
		{
			var ncId = (string)simpleContextEl.Attribute("naturalClass");
			if (!ctx.SegmentClassIds.Contains(ncId))
			{
				throw new GrammarAuthorException(
					$"{context}: environment references natural class \"{ncId}\" which is not a supported SegmentNaturalClass (a FeatureNaturalClass is supported only as the any-stem pattern)");
			}
			return ncId;
		}

		private static string RequireSegment(XElement segmentEl, ParseCtx ctx, string context)
		{
			var segId = (string)segmentEl.Attribute("segment");
			if (!ctx.SegmentIds.Contains(segId))
				throw new GrammarAuthorException($"{context}: environment references segment \"{segId}\" which was not declared");
			if (!FieldWorksEnvironmentSyntax.IsSafeInEnvironment(ctx.SegmentRepresentations[segId]))
				throw new GrammarAuthorException($"{context}: environment segment \"{segId}\" is written \"{ctx.SegmentRepresentations[segId]}\", which an environment string cannot hold (unsupported: '_', '#', '[', ']', '(', ')' and spaces split FieldWorks environment text, HCLoader.cs:2309-2315)");
			return segId;
		}

		private static List<LexicalEntryModel> ParseLexicalEntries(XElement stratum, ParseCtx ctx, bool inClitics = false)
		{
			var result = new List<LexicalEntryModel>();
			var container = stratum.Element("LexicalEntries");
			if (container == null)
				return result;
			foreach (var el in container.Elements("LexicalEntry"))
			{
				var id = (string)el.Attribute("id");
				RegisterId(ctx.SeenIds, id, "LexicalEntry");
				RefuseIfInactive(el, $"LexicalEntry \"{id}\"");
				if ((string)el.Attribute("partial") == "true")
					throw new GrammarAuthorException($"LexicalEntry \"{id}\": partial=\"true\" is unsupported");
				if ((string)el.Attribute("family") != null)
					throw new GrammarAuthorException($"LexicalEntry \"{id}\": family attribute is unsupported (Families unsupported)");
				if ((string)el.Attribute("subcategorizations") != null)
					throw new GrammarAuthorException($"LexicalEntry \"{id}\": subcategorizations attribute is unsupported (SyntacticRules unsupported)");
				if ((string)el.Attribute("obligatoryHeadFeatures") != null || (string)el.Attribute("obligatoryFootFeatures") != null)
					throw new GrammarAuthorException($"LexicalEntry \"{id}\": obligatoryHeadFeatures/obligatoryFootFeatures are unsupported (feature systems unsupported)");
				if ((string)el.Attribute("morphologicalRules") != null)
					throw new GrammarAuthorException($"LexicalEntry \"{id}\": morphologicalRules attribute is unsupported in this slice");

				var posId = (string)el.Attribute("partOfSpeech");
				if (posId != null && !ctx.PartOfSpeechIds.Contains(posId))
					throw new GrammarAuthorException($"LexicalEntry \"{id}\": partOfSpeech=\"{posId}\" is not a declared PartOfSpeech");

				var ruleFeatureIds = SplitIds((string)el.Attribute("ruleFeatures"));
				foreach (var f in ruleFeatureIds)
				{
					if (!ctx.MprFeatureIds.Contains(f))
						throw new GrammarAuthorException($"LexicalEntry \"{id}\": ruleFeatures references unknown feature \"{f}\"");
				}

				RefuseIfPresent(el, "AssignedHeadFeatures", $"LexicalEntry \"{id}\"");
				RefuseIfPresent(el, "AssignedFootFeatures", $"LexicalEntry \"{id}\"");
				RefuseIfPresent(el, "Properties", $"LexicalEntry \"{id}\"");

				var allomorphsEl = el.Element("Allomorphs");
				var allomorphs = new List<AllomorphModel>();
				foreach (var alloEl in allomorphsEl.Elements("Allomorph"))
				{
					var alloId = (string)alloEl.Attribute("id");
					RegisterId(ctx.SeenIds, alloId, "Allomorph");
					RefuseIfInactive(alloEl, $"Allomorph \"{alloId}\"");
					if ((string)alloEl.Attribute("stemName") != null)
						throw new GrammarAuthorException($"Allomorph \"{alloId}\": stemName is unsupported (StemNames unsupported)");
					RefuseIfPresent(alloEl, "ExcludedEnvironments", $"Allomorph \"{alloId}\"");
					RefuseIfPresent(alloEl, "Properties", $"Allomorph \"{alloId}\"");

					var shape = (string)alloEl.Element("PhoneticShape");
					RefuseGuesserPatternRoot(shape, id, alloId, ctx);
					var environments = new List<EnvironmentModel>();
					var reqEnvEl = alloEl.Element("RequiredEnvironments");
					if (reqEnvEl != null)
					{
						foreach (var envEl in reqEnvEl.Elements("Environment"))
							environments.Add(ParseEnvironment(envEl, ctx, $"Allomorph \"{alloId}\""));
					}
					allomorphs.Add(new AllomorphModel { Id = alloId, Shape = shape, RequiredEnvironments = environments });
				}
				if (allomorphs.Count == 0)
					throw new GrammarAuthorException($"LexicalEntry \"{id}\": no Allomorph elements (unsupported)");

				result.Add(new LexicalEntryModel
				{
					Id = id,
					PartOfSpeechId = posId,
					MorphemeId = (string)el.Element("MorphemeId"),
					Gloss = (string)el.Element("Gloss"),
					InCliticsStratum = inClitics,
					Allomorphs = allomorphs,
					RuleFeatureIds = ruleFeatureIds,
				});
			}
			return result;
		}

		// The only five values HCLoader.GetAdjacency (HCLoader.cs:2241-2255) recognizes.
		private static readonly HashSet<string> ValidAdjacencyValues = new HashSet<string>
		{
			"anywhere", "somewhereToLeft", "somewhereToRight", "adjacentToLeft", "adjacentToRight",
		};

		private static List<CoOccurrenceRuleModel> ParseCoOccurrenceRules(XElement containerEl, bool isAllomorph, HashSet<string> validIds)
		{
			var result = new List<CoOccurrenceRuleModel>();
			if (containerEl == null)
				return result;
			var childName = isAllomorph ? "AllomorphCoOccurrenceRule" : "MorphemeCoOccurrenceRule";
			var primaryAttr = isAllomorph ? "primaryAllomorph" : "primaryMorpheme";
			var othersAttr = isAllomorph ? "otherAllomorphs" : "otherMorphemes";
			var idKind = isAllomorph ? "Allomorph or MorphologicalSubrule" : "MorphologicalRule or LexicalEntry";
			foreach (var el in containerEl.Elements())
			{
				if (el.Name != childName)
					throw new GrammarAuthorException($"{containerEl.Name} contains unsupported element <{el.Name}>");
				var primary = (string)el.Attribute(primaryAttr);
				var type = (string)el.Attribute("type") ?? "exclude";
				if (type == "require")
				{
					throw new GrammarAuthorException(
						$"{childName} {primaryAttr}=\"{primary}\" has type=\"require\" (unsupported -- only type=\"exclude\" is supported in this slice)");
				}
				if (type != "exclude")
					throw new GrammarAuthorException($"{childName} {primaryAttr}=\"{primary}\": unsupported type=\"{type}\"");

				if (!validIds.Contains(primary))
				{
					throw new GrammarAuthorException(
						$"{childName} {primaryAttr}=\"{primary}\" is not a known {idKind}");
				}

				var isActive = (string)el.Attribute("isActive") != "no";
				var adjacency = (string)el.Attribute("adjacency") ?? "anywhere";
				if (!ValidAdjacencyValues.Contains(adjacency))
				{
					throw new GrammarAuthorException(
						$"{childName} {primaryAttr}=\"{primary}\": unsupported adjacency=\"{adjacency}\"");
				}
				var others = SplitIds((string)el.Attribute(othersAttr));
				foreach (var otherId in others)
				{
					if (!validIds.Contains(otherId))
					{
						throw new GrammarAuthorException(
							$"{childName} {primaryAttr}=\"{primary}\": {othersAttr} references \"{otherId}\" which is not a known {idKind}");
					}
				}
				result.Add(new CoOccurrenceRuleModel
				{
					PrimaryId = primary,
					OtherIds = others,
					Adjacency = adjacency,
					IsActive = isActive,
					IsAllomorphRule = isAllomorph,
				});
			}
			return result;
		}

		private static void RefuseIfPresent(XElement parent, string childName, string context = null)
		{
			if (parent.Element(childName) != null)
				throw new GrammarAuthorException($"{(context != null ? context + ": " : "")}<{childName}> is present (unsupported in this slice)");
		}

		private static void RefuseIfInactive(XElement el, string label)
		{
			if ((string)el.Attribute("isActive") == "no")
				throw new GrammarAuthorException($"{label}: isActive=\"no\" is unsupported outside MorphemeCoOccurrenceRule/AllomorphCoOccurrenceRule");
		}

		// Refuses the first key reused across kinds -- covers DTD id attributes plus
		// AffixTemplate/Slot Name text and the synthetic co-occurrence-rule keys, since
		// AuthorResult.GuidMap is keyed by all of them in one document-global space.
		private static void RegisterId(Dictionary<string, string> seenIds, string id, string elementKind)
		{
			IdRegistry.Register(seenIds, id, elementKind, firstKind =>
				$"key \"{id}\" is used by both a {firstKind} and a {elementKind} (unsupported -- GuidMap is keyed by one document-global namespace of ids, Names, and synthetic co-occurrence keys)");
		}

		private static List<string> SplitIds(string value)
		{
			return string.IsNullOrEmpty(value)
				? new List<string>()
				: value.Split((char[])null, StringSplitOptions.RemoveEmptyEntries).ToList();
		}
	}
}
