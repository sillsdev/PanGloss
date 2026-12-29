# grammar.rule.deletion-tail-filter

Deletion filter

Level: **info**

## Explanation

When PanGloss analyses a word it must undo every deletion rule. For a rule that deletes a segment found only in suffixes, it can restore the segment only where the rest of the word can follow it, which saves work. It does this only for a grammar without phonological features, where every phonological rule changes one segment, joins several segments into one, or inserts one segment at every place at once, and every affix and compound leaves its base in one unchanged piece. The description says which rules this applies to, or what stops it. If one rule alone keeps the whole grammar out, the description names it; if several do, or the grammar has features, nothing is reported. A single deletion is left out when a root or prefix holds the segment, when the rule takes several segments at once, or when its test would be too large. A supplied root holding such a segment switches the filter off for that session. Where the filter acts, the restored segments of one gap are also held together as one set of sounds.

## What to do

No FieldWorks correction is needed. The filter is meant to change no reading; if a word parses only with it off, report the grammar and the word. Change the grammar only if the description of a rule shows that it does not do what you meant.

## Background

# How the parser uses a FieldWorks project

The importer reads FieldWorks project data and builds a grammar the parser can run. A diagnostic identifies a source condition or a construction the parser could not represent. Read its description for the named object, field, and observed cause.

Some findings describe source data that is missing or inconsistent. Others describe a valid construction that the current parser skips, approximates, or handles with a reduced set of constraints. The next step depends on the outcome: repair a demonstrated source defect, and preserve valid linguistic data when the finding describes a parser limitation.

A FieldWorks destination is included only when the relevant tool path is known. A missing destination means the finding is grammar-wide, its source owner varies, or no verified editable field is established. Use the diagnostic description to locate the source data, then report a valid case the parser cannot preserve.

[All diagnostic codes](../grammar-diagnostics-reference.md) · [Report format](../grammar-diagnostics.md)
