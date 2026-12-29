#!/usr/bin/env python3
"""Write grammar.xml, the invented example grammar of the paper, for HermitCrab."""
import sys
SEGS = "aeiu" "kstpnlm"
NOUNS = {"mat": "stone", "pilu": "fish", "sane": "river", "tika": "bird", "luma": "fire", "kisa": "net"}
VERBS = {"pana": "carry", "sulit": "sing", "keta": "break"}
# name: (gloss, side, material, category)
AFFIXES = {
    "ne": ("my", "pre", "ne", "N"), "i": ("this", "pre", "i", "N"),
    "ka": ("PL", "suf", "ka", "N"), "si": ("in", "suf", "si", "N"), "nu": ("DIM", "suf", "nu", "N"),
    "pe": ("with", "suf", "pe", "N"), "lim": ("big", "suf", "lim", "N"), "ma": ("TOP", "suf", "ma", "N"),
    "sa": ("NEG", "pre", "sa", "V"), "mi": ("us", "suf", "mi", "V"),
    "ta": ("PST", "suf", "ta", "V"), "ku": ("FUT", "suf", "ku", "V"),
}
STEM = '<OptionalSegmentSequence min="1" max="-1"><SimpleContext naturalClass="any" /></OptionalSegmentSequence>'

def affix(k):
    gloss, side, mat, pos = AFFIXES[k]
    ins = f"<InsertSegments><PhoneticShape>{mat}</PhoneticShape></InsertSegments>"
    copy = f'<CopyFromInput index="st_{k}" />'
    out = ins + copy if side == "pre" else copy + ins
    return f'''          <MorphologicalRule id="r_{k}" requiredPartsOfSpeech="{pos}" outputPartOfSpeech="{pos}">
            <Name>{"" if side == "pre" else "-"}{mat}{"-" if side == "pre" else ""}</Name>
            <MorphologicalSubrules><MorphologicalSubrule id="s_{k}">
              <MorphologicalInput><PhoneticSequence id="st_{k}">{STEM}</PhoneticSequence></MorphologicalInput>
              <MorphologicalOutput>{out}</MorphologicalOutput>
            </MorphologicalSubrule></MorphologicalSubrules>
            <MorphemeId>{gloss}</MorphemeId>
          </MorphologicalRule>'''

def compound():
    h, n = (f'<PhoneticSequence id="{i}">{STEM}</PhoneticSequence>' for i in ("head", "nonhead"))
    return f'''          <CompoundingRule id="r_cmp" headPartsOfSpeech="N" nonHeadPartsOfSpeech="N" outputPartOfSpeech="N">
            <Name>compound</Name>
            <CompoundingSubrules><CompoundingSubrule>
              <HeadMorphologicalInput>{h}</HeadMorphologicalInput>
              <NonHeadMorphologicalInput>{n}</NonHeadMorphologicalInput>
              <MorphologicalOutput><CopyFromInput index="nonhead" /><CopyFromInput index="head" /></MorphologicalOutput>
            </CompoundingSubrule></CompoundingSubrules>
          </CompoundingRule>'''

def entry(form, gloss, pos):
    return f'''          <LexicalEntry id="e_{form}" partOfSpeech="{pos}">
            <Allomorphs><Allomorph id="a_{form}"><PhoneticShape>{form}</PhoneticShape></Allomorph></Allomorphs>
            <MorphemeId>{gloss}</MorphemeId>
          </LexicalEntry>'''

def grammar(compounding=True):
    segs = "\n".join(f'        <SegmentDefinition id="c_{c}"><Representations><Representation>{c}</Representation></Representations></SegmentDefinition>' for c in SEGS)
    free = " ".join(f"r_{k}" for k, a in AFFIXES.items() if a[3] == "N") + (" r_cmp" if compounding else "")
    rules = "\n".join([affix(k) for k in AFFIXES] + ([compound()] if compounding else []))
    roots = "\n".join([entry(f, g, "N") for f, g in NOUNS.items()] + [entry(f, g, "V") for f, g in VERBS.items()])
    return f'''<?xml version="1.0" encoding="utf-8"?>
<!DOCTYPE HermitCrabInput SYSTEM "HermitCrabInput.dtd">
<HermitCrabInput>
  <Language>
    <Name>PaperExample</Name>
    <PartsOfSpeech>
      <PartOfSpeech id="N"><Name>noun</Name></PartOfSpeech>
      <PartOfSpeech id="V"><Name>verb</Name></PartOfSpeech>
    </PartsOfSpeech>
    <CharacterDefinitionTable id="table">
      <Name>Main</Name>
      <SegmentDefinitions>
{segs}
      </SegmentDefinitions>
    </CharacterDefinitionTable>
    <NaturalClasses><FeatureNaturalClass id="any"><Name>any</Name></FeatureNaturalClass></NaturalClasses>
    <PhonologicalRuleDefinitions>
      <PhonologicalRule id="p_del">
        <Name>t is lost before k</Name>
        <PhoneticInput><PhoneticSequence><Segment segment="c_t" /></PhoneticSequence></PhoneticInput>
        <PhonologicalSubrules><PhonologicalSubrule>
          <PhoneticOutput />
          <Environment><RightEnvironment><PhoneticTemplate><PhoneticSequence><Segment segment="c_k" /></PhoneticSequence></PhoneticTemplate></RightEnvironment></Environment>
        </PhonologicalSubrule></PhonologicalSubrules>
      </PhonologicalRule>
    </PhonologicalRuleDefinitions>
    <Strata>
      <Stratum characterDefinitionTable="table" morphologicalRuleOrder="unordered" morphologicalRules="{free}" phonologicalRules="p_del">
        <Name>Main</Name>
        <MorphologicalRuleDefinitions>
{rules}
        </MorphologicalRuleDefinitions>
        <AffixTemplates>
          <AffixTemplate requiredPartsOfSpeech="V">
            <Name>verb</Name>
            <Slot optional="true" morphologicalRules="r_mi"><Name>object</Name></Slot>
            <Slot morphologicalRules="r_ta r_ku"><Name>tense</Name></Slot>
            <Slot optional="true" morphologicalRules="r_sa"><Name>negation</Name></Slot>
          </AffixTemplate>
        </AffixTemplates>
        <LexicalEntries>
{roots}
        </LexicalEntries>
      </Stratum>
    </Strata>
  </Language>
</HermitCrabInput>
'''

if __name__ == "__main__":
    open("grammar.xml", "w").write(grammar())
    open("grammar-no-compounds.xml", "w").write(grammar(compounding=False))
