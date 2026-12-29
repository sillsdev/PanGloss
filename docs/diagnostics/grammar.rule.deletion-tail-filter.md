# grammar.rule.deletion-tail-filter

Deletion filter

Level: **info**

## Explanation

When PanGloss analyses a word it must undo every deletion rule. For a rule that deletes a segment found only in suffixes, it can restore the segment only where the rest of the word can follow it, which saves work. The description says which rules this applies to, or which condition stops it: an affix, root, compound or earlier rule that the test does not follow, a rule that takes several segments at once, a root or prefix that holds the segment, a rule that turns another segment into a deleted one, a rule that looks across a repeated part holding segments it changes, a rule whose places can undo what each other needs (or that is too unusual to check for this), or a test over its size limit. A supplied root holding such a segment switches the filter off for that session. Where the filter acts, the restored segments of one gap are also held together as one set of sounds.

## What to do

No FieldWorks correction is needed. The filter is meant to change no reading; if a word parses only with it off, report the grammar and the word. Change the grammar only if the description of a rule or affix shows that it does not do what you meant.

## Background

# How the parser uses a FieldWorks project

The importer reads FieldWorks project data and builds a grammar the parser can run. A diagnostic identifies a source condition or a construction the parser could not represent. Read its description for the named object, field, and observed cause.

Some findings describe source data that is missing or inconsistent. Others describe a valid construction that the current parser skips, approximates, or handles with a reduced set of constraints. The next step depends on the outcome: repair a demonstrated source defect, and preserve valid linguistic data when the finding describes a parser limitation.

A FieldWorks destination is included only when the relevant tool path is known. A missing destination means the finding is grammar-wide, its source owner varies, or no verified editable field is established. Use the diagnostic description to locate the source data, then report a valid case the parser cannot preserve.

[All diagnostic codes](../grammar-diagnostics-reference.md) · [Report format](../grammar-diagnostics.md)
