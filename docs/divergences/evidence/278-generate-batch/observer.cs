using System;
using System.Linq;
using System.Collections.Generic;
using SIL.Machine.FeatureModel;
using SIL.Machine.Morphology.HermitCrab;

var language = XmlLanguageLoader.Load(args[0]);
var morpher = new Morpher(new TraceManager(), language);
var stratum = language.Strata[0];
var rules = stratum.MorphologicalRules.Concat(stratum.AffixTemplates.SelectMany(t => t.Slots.SelectMany(sl => sl.Rules))).OfType<MorphemicMorphologicalRule>().ToDictionary(r => r.Id);
// The exported XML names each morpheme by its MSA guid (MorphemeId); the TSV keeps the short labels.
var ids = new Dictionary<string, string> {
  ["root-id"] = "00000000-0000-0000-0000-000000000042",
  ["root2-id"] = "00000000-0000-0000-0000-000000000044",
  ["infl-id"] = "00000000-0000-0000-0000-000000000052",
  ["deriv-id"] = "00000000-0000-0000-0000-000000000072",
};
string[][] combos = { new string[0], new[]{"infl-id"}, new[]{"deriv-id"}, new[]{"deriv-id","infl-id"}, new[]{"infl-id","deriv-id"} };
foreach (var rootId in new[]{"root-id", "root2-id"}) {
  var root = stratum.Entries.Single(e => e.Id == ids[rootId]);
  foreach (var c in combos) {
    var ms = c.Select(n => (Morpheme)rules[ids[n]]).ToArray();
    var s = morpher.GenerateWords(root, ms, FeatureStruct.New().Value).OrderBy(x => x, StringComparer.Ordinal);
    Console.WriteLine(rootId + "\t" + string.Join("+", c.DefaultIfEmpty("(root)")) + "\t" + string.Join(";", s));
  }
}
