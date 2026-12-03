using System;
using System.Linq;
using System.Collections.Generic;
using SIL.Machine.FeatureModel;
using SIL.Machine.Morphology.HermitCrab;

var language = XmlLanguageLoader.Load(args[0]);
var morpher = new Morpher(new TraceManager(), language);
var rules = new List<MorphemicMorphologicalRule>();
foreach (var st in language.Strata) {
  rules.AddRange(st.MorphologicalRules.OfType<MorphemicMorphologicalRule>());
  rules.AddRange(st.AffixTemplates.SelectMany(t => t.Slots.SelectMany(sl => sl.Rules)).OfType<MorphemicMorphologicalRule>());
}
var seqs = new List<MorphemicMorphologicalRule[]> { new MorphemicMorphologicalRule[0] };
foreach (var r in rules) seqs.Add(new[]{r});
foreach (var a in rules) foreach (var b in rules) if (a != b) seqs.Add(new[]{a,b});
foreach (var st in language.Strata) foreach (var root in st.Entries) {
  foreach (var c in seqs) {
    IEnumerable<string> s;
    try { s = morpher.GenerateWords(root, c.Cast<Morpheme>(), FeatureStruct.New().Value).OrderBy(x => x, StringComparer.Ordinal).ToList(); }
    catch (Exception e) { s = new[]{"ERR:" + e.GetType().Name}; }
    var surf = string.Join(";", s);
    if (surf.Length > 0) Console.WriteLine(root.Id + "\t" + string.Join("+", c.Select(x => x.Id).DefaultIfEmpty("(root)")) + "\t" + surf);
  }
}
